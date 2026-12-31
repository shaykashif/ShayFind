use serde_json::Value;
use shay_recordings::{frames, speech};
use std::path::PathBuf;

fn path(key: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(key).unwrap_or_else(|| panic!("set {key}")))
}

#[cfg(unix)]
#[test]
#[ignore = "requires a packaged app and installed Recordings pack"]
fn packaged_media() -> anyhow::Result<()> {
    use std::{fs, process::Command};
    let app = path("SHAYFIND_RECORDING_APP");
    let pack = path("SHAYFIND_RECORDING_PACK");
    let dir = std::env::temp_dir().join(format!("shayfind-media-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let video = dir.join("two shots.mkv");
    // A non-silent tone exercises the speech model loader and VAD. The
    // lossless video contains a single cut at exactly two seconds.
    assert!(Command::new(pack.join("ffmpeg/ffmpeg"))
        .args(["-loglevel", "error", "-nostdin", "-f", "lavfi", "-i",
            "color=blue:s=160x90:r=4:d=2[b];color=red:s=160x90:r=4:d=2[r];[b][r]concat=n=2:v=1:a=0",
            "-f", "lavfi", "-i", "sine=frequency=500:sample_rate=16000:duration=4",
            "-c:v", "ffv1", "-c:a", "pcm_s16le"])
        .arg(&video).status()?.success());
    let mut cuts = vec![];
    frames(&video, &pack, 8, |frame| {
        assert_eq!((frame.width, frame.height), (160, 90));
        cuts.push((frame.start, frame.rgb[0] > frame.rgb[2]));
        Ok(())
    })?;
    assert_eq!(cuts, [(0., false), (2., true)]);
    assert!(speech(&video, &app, &pack)?.is_empty());
    let playlist = dir.join("nested.mkv");
    fs::write(&playlist, b"ffconcat version 1.0\nfile 'two shots.mkv'\n")?;
    assert!(frames(&playlist, &pack, 1, |_| Ok(())).is_err());
    fs::remove_file(playlist)?;
    fs::remove_file(video)?;
    println!("Matched both frame timestamps, rejected a playlist and found no speech in a tone");

    if let Some(voice) = std::env::var_os("SHAYFIND_TEST_VOICE") {
        let wav = dir.join("boarding pass.wav");
        assert!(
            Command::new(voice)
                .args(["-v", "en-us", "-s", "130", "-w"])
                .arg(&wav)
                .arg("Please bring your passport and boarding pass to the airport.")
                .status()?
                .success()
        );
        let turns = speech(&wav, &app, &pack)?;
        fs::remove_file(wav)?;
        let text = turns
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        println!("Generated speech transcript: {text}");
        assert!(text.to_lowercase().contains("passport"));
        assert!(text.contains("Speaker 1"));
        for turn in turns {
            let words = turn.words.as_array().unwrap();
            assert!(turn.end > turn.start && !words.is_empty());
            assert_eq!(words.first().unwrap()["start"], turn.start);
            assert_eq!(words.last().unwrap()["end"], turn.end);
        }
    }
    fs::remove_dir(dir)?;
    Ok(())
}

#[test]
#[ignore = "requires the pinned local Recordings runtime and synthetic fixtures"]
fn synthetic() -> anyhow::Result<()> {
    let root = path("SHAYFIND_RECORDING_FIXTURE");
    let app = path("SHAYFIND_RECORDING_APP");
    let pack = path("SHAYFIND_RECORDING_PACK");
    let reference: Value = serde_json::from_slice(&std::fs::read(root.join("reference.json"))?)?;
    for name in ["test.wav", "test.mp4"] {
        let start = std::time::Instant::now();
        let turns = speech(&root.join(name), &app, &pack)?;
        let expected = reference[name].as_array().unwrap();
        assert_eq!(turns.len(), expected.len());
        let mut max_delta = 0f64;
        let mut count = 0;
        for (t, e) in turns.iter().zip(expected) {
            assert_eq!(t.text, e["text"]);
            let words = t.words.as_array().unwrap();
            let old = e["words"].as_array().unwrap();
            assert_eq!(words.len(), old.len());
            for (x, y) in words.iter().zip(old) {
                assert_eq!(x["word"], y["word"]);
                for key in ["start", "end"] {
                    max_delta =
                        max_delta.max((x[key].as_f64().unwrap() - y[key].as_f64().unwrap()).abs());
                }
            }
            count += words.len();
            assert_eq!(words[0]["start"].as_f64().unwrap(), t.start);
            assert_eq!(words.last().unwrap()["end"].as_f64().unwrap(), t.end);
        }
        println!(
            "{name} {count} words, maximum clock difference {max_delta:.3}s in {:?}",
            start.elapsed()
        );
        // One Whisper timestamp tick. Do not accept transcription changes.
        assert!(max_delta <= 0.020001);
        assert!(turns.iter().any(|t| t.text.contains("Speaker 1")));
        assert!(
            turns
                .iter()
                .any(|t| t.text.to_ascii_lowercase().contains("passport"))
        );
    }
    assert!(speech(&root.join("scenes.mp4"), &app, &pack)?.is_empty());
    let mut positions = vec![];
    frames(&root.join("scenes.mp4"), &pack, usize::MAX, |frame| {
        assert_eq!(frame.rgb.len(), (frame.width * frame.height * 3) as usize);
        positions.push(frame.start);
        Ok(())
    })?;
    assert_eq!(positions, [0., 12., 24.]);
    positions.clear();
    frames(&root.join("test.mp4"), &pack, 1, |f| {
        positions.push(f.start);
        Ok(())
    })?;
    assert_eq!(positions, [0.]);
    // A playlist masquerading as an MP4 cannot open a second local file.
    let playlist = root.join("nested.mp4");
    std::fs::write(&playlist, b"ffconcat version 1.0\nfile 'test.mp4'\n")?;
    assert!(frames(&playlist, &pack, 1, |_| Ok(())).is_err());
    Ok(())
}
