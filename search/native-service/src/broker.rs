//! Isolate native search so idle and cancellation release ONNX and ANN memory.
use crate::host::send;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// Keep pipe I/O off the lane thread. If a worker stalls during either a read
// or a write, the lane can still terminate the child and reap both handles.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_REPLY: u64 = 32 * 1024 * 1024;

struct Reader {
    child: Child,
    input: Option<Sender<Value>>,
    output: Receiver<Value>,
    pump: Option<JoinHandle<()>>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.input.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
    }
}

impl Reader {
    fn start(app: &Path, home: &Path) -> Result<Self> {
        let child = crate::background(std::env::current_exe()?)
            .current_dir(app)
            .env("SHAYFIND_TEST_HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .arg("--reader")
            .spawn()?;
        let (input, requests) = mpsc::channel::<Value>();
        let (replies, output) = mpsc::channel();
        let mut reader = Self {
            child,
            input: Some(input),
            output,
            pump: None,
        };
        let mut writer = reader.child.stdin.take().context("missing input pipe")?;
        #[cfg(unix)]
        shay_store::send_key(home, &mut writer)?;
        let mut lines = BufReader::new(reader.child.stdout.take().context("missing reply pipe")?);
        reader.pump = Some(thread::Builder::new().spawn(move || {
            for req in requests {
                if serde_json::to_writer(&mut writer, &req).is_err()
                    || writer.write_all(b"\n").is_err()
                {
                    break;
                }
                let mut line = Vec::new();
                if (&mut lines)
                    .take(MAX_REPLY)
                    .read_until(b'\n', &mut line)
                    .is_err()
                    || line.last() != Some(&b'\n')
                {
                    break;
                }
                let Ok(response) = serde_json::from_slice::<Value>(&line) else {
                    break;
                };
                if !response.is_object()
                    || response["id"] != req["id"]
                    || replies.send(response).is_err()
                {
                    break;
                }
            }
        })?);
        Ok(reader)
    }

    fn read(&self, value: Value, epoch: u64, state: &Mutex<State>) -> Result<Value> {
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        self.input
            .as_ref()
            .context("missing pipe")?
            .send(value)
            .map_err(|_| anyhow::anyhow!("reader stopped"))?;
        loop {
            ensure!(state.lock().unwrap().epoch == epoch, "reader invalidated");
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(!remaining.is_zero(), "reader timeout");
            match self
                .output
                .recv_timeout(remaining.min(Duration::from_millis(40)))
            {
                Ok(response) => return Ok(response),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => anyhow::bail!("reader stopped"),
            }
        }
    }
}

// An idle/reset revokes the entire previous reader. Typing supersedes only
// typing, never an explicit quote, suggestion, related-file or example request.
#[derive(Default)]
struct State {
    epoch: u64,
    typing: u64,
    stopping: bool,
}

struct Request {
    value: Value,
    epoch: u64,
    typing: Option<u64>,
    ack: Option<Sender<()>>,
}

impl State {
    fn tag(&mut self, value: Value, ack: Option<Sender<()>>) -> Request {
        let typing = match value["op"].as_str() {
            Some("idle") => {
                self.epoch += 1;
                None
            }
            Some("search" | "answer") => {
                self.typing += 1;
                Some(self.typing)
            }
            _ => None,
        };
        Request {
            value,
            epoch: self.epoch,
            typing,
            ack,
        }
    }

    fn current(&self, epoch: u64, typing: Option<u64>) -> bool {
        self.epoch == epoch && typing.is_none_or(|seq| seq == self.typing)
    }
}

pub struct Lane {
    tx: Option<Sender<Request>>,
    state: Arc<Mutex<State>>,
    join: Option<JoinHandle<()>>,
}

impl Lane {
    pub fn send(&self, value: Value) -> Result<()> {
        // Internal invalidation is a barrier before deleting catalog rows
        // or changing packs. Public idle requests get an asynchronous reply.
        let (ack, done) = if value["op"] == "idle" && value["id"].is_null() {
            let (tx, rx) = mpsc::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let req = self.state.lock().unwrap().tag(value, ack);
        self.tx
            .as_ref()
            .context("lane stopped")?
            .send(req)
            .map_err(|_| anyhow::anyhow!("lane stopped"))?;
        if let Some(done) = done {
            done.recv_timeout(Duration::from_secs(5))
                .context("reader reset failed")?;
        }
        Ok(())
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock().unwrap();
            state.epoch += 1;
            state.stopping = true;
        }
        self.tx.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub fn reader(app: PathBuf, home: PathBuf) -> Lane {
    let (tx, rx) = mpsc::channel::<Request>();
    let state = Arc::new(Mutex::new(State::default()));
    let shared = Arc::clone(&state);
    let join = thread::spawn(move || {
        let mut worker = None;
        loop {
            let Request {
                value,
                epoch,
                typing,
                ack,
            } = match rx.recv_timeout(Duration::from_secs(90)) {
                Ok(req) => req,
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    worker = None;
                    continue;
                }
            };
            let id = value["id"].clone();
            if value["op"] == "idle" {
                worker = None;
                if let Some(ack) = ack {
                    let _ = ack.send(());
                } else if !shared.lock().unwrap().stopping {
                    send(json!({"id":id,"ok":true}));
                }
                continue;
            }
            let cancelled = || json!({"id":id,"ok":true,"results":[],"ms":0});
            {
                let guard = shared.lock().unwrap();
                if guard.stopping {
                    break;
                }
                if !guard.current(epoch, typing) {
                    send(cancelled());
                    continue;
                }
            }
            let result = (|| -> Result<Value> {
                if worker.is_none() {
                    worker = Some(Reader::start(&app, &home)?);
                }
                worker.as_ref().unwrap().read(value, epoch, &shared)
            })();
            if result.is_err() {
                worker = None;
            }
            // Serialize publication with invalidation so no old payload can
            // reach the client after a reset, even if it raced a pipe reply.
            let guard = shared.lock().unwrap();
            if guard.stopping {
                break;
            }
            if !guard.current(epoch, typing) {
                send(cancelled());
            } else {
                send(result.unwrap_or_else(|_|json!({"id":id,"ok":false,"error":"Search worker unavailable. Try the search again."})));
            }
        }
    });
    Lane {
        tx: Some(tx),
        state,
        join: Some(join),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_preserves_explicit_requests_but_reset_revokes_everything() {
        let mut state = State::default();
        let queued = ["search", "quote", "related", "example", "suggest", "answer"]
            .map(|op| state.tag(json!({"op":op}), None));
        let current = |s: &State, r: &Request| s.current(r.epoch, r.typing);
        assert!(!current(&state, &queued[0]));
        assert!(queued[1..].iter().all(|req| current(&state, req)));
        state.tag(json!({"op":"idle"}), None);
        assert!(!queued.iter().any(|req| current(&state, req)));
    }
}
