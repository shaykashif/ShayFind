//! Read the release's encrypted leaf representation directly. New ranges
//! use the same three subspace iterations and balanced median splits.
use super::{BUCKET, decode, dot, empty, fill, generation, load, ranges, save};
use anyhow::{Result, ensure};
use shay_store::rusqlite::{
    Connection, OptionalExtension, Transaction, TransactionBehavior, params,
};
use std::collections::{HashMap, VecDeque};
use usearch::Index;

const CELL: usize = 128;
const MAX_LEAVES: usize = 256;

// Fixed stream of standard-normal initial directions, independent of all
// files and queries. Generated once with the release's deterministic seed:
// np.random.default_rng(43).standard_normal(512*8,dtype=np.float32)
//   .astype("<f4").tofile("seed43.f32")
// Every dimension/depth pair uses a prefix, reshaped in row-major order.
const RANDOM: &[u8] = include_bytes!("seed43.f32");

fn normalize(row: &mut [f32]) {
    let len = dot(row, row).sqrt().max(1e-12);
    for v in row {
        *v /= len;
    }
}

fn partitions(rows: &[(i64, Vec<f32>)], dim: usize) -> Result<Vec<Vec<usize>>> {
    let n = rows.len();
    let depth = (n / CELL).checked_ilog2().unwrap_or(0) as usize;
    let mut sets = vec![(0..n).collect::<Vec<_>>()];
    if depth == 0 {
        return Ok(sets);
    }
    ensure!(dim * depth * 4 <= RANDOM.len(), "unsupported router width");
    let seed = decode(&RANDOM[..dim * depth * 4], dim * depth)?;
    let mut axes: Vec<Vec<f32>> = (0..depth)
        .map(|j| seed.chunks_exact(depth).map(|r| r[j]).collect())
        .collect();
    let k = n.min(1024);
    let mut sample: Vec<Vec<f32>> = (0..k)
        .map(|i| rows[i * (n - 1) / (k - 1)].1.clone())
        .collect();
    let mut means = vec![0.0; dim];
    for row in &sample {
        for (m, x) in means.iter_mut().zip(row) {
            *m += *x;
        }
    }
    for m in &mut means {
        *m /= k as f32;
    }
    for row in &mut sample {
        for (x, m) in row.iter_mut().zip(&means) {
            *x -= *m;
        }
    }
    for _ in 0..3 {
        // Thin QR via reorthogonalized modified Gram-Schmidt. Sign changes
        // simply swap sibling partitions in the balanced tree.
        for j in 0..depth {
            let mut axis = vec![0f32; dim];
            for row in &sample {
                let coef = dot(row, &axes[j]);
                for (a, x) in axis.iter_mut().zip(row) {
                    *a += x * coef;
                }
            }
            for _ in 0..2 {
                for prior in &axes[..j] {
                    let coef = dot(prior, &axis);
                    for (a, x) in axis.iter_mut().zip(prior) {
                        *a -= x * coef;
                    }
                }
            }
            normalize(&mut axis);
            axes[j] = axis;
        }
    }
    for axis in axes {
        let projections: Vec<_> = rows.iter().map(|r| dot(&r.1, &axis)).collect();
        let mut next = Vec::with_capacity(sets.len() * 2);
        for mut ids in sets {
            let mid = ids.len() / 2;
            ids.select_nth_unstable_by(mid, |a, b| projections[*a].total_cmp(&projections[*b]));
            let tail = ids.split_off(mid);
            next.push(ids);
            next.push(tail);
        }
        sets = next;
    }
    Ok(sets)
}

struct Cell {
    center: Vec<u8>,
    members: Vec<u8>,
    codes: Vec<u8>,
}

fn pack(rows: &[(i64, Vec<f32>)], dim: usize) -> Result<Vec<Cell>> {
    let mut out = Vec::new();
    for ids in partitions(rows, dim)? {
        let mut center = vec![0f32; dim];
        let mut members = Vec::with_capacity(ids.len() * 8);
        let mut codes = Vec::with_capacity(ids.len() * dim);
        for &id in &ids {
            let (key, row) = &rows[id];
            members.extend_from_slice(&key.to_le_bytes());
            for (c, x) in center.iter_mut().zip(row) {
                *c += x;
                codes.push((x * 255.0).round_ties_even().clamp(-127., 127.) as i8 as u8);
            }
        }
        for v in &mut center {
            *v /= ids.len() as f32;
        }
        normalize(&mut center);
        out.push(Cell {
            center: center.into_iter().flat_map(f32::to_le_bytes).collect(),
            members,
            codes,
        });
    }
    Ok(out)
}

fn build(db: &Connection, space: &str, dim: usize) -> Result<Index> {
    let graph = empty(dim)?;
    let mut rows = db.prepare("SELECT id,center FROM cells WHERE space=? ORDER BY id")?;
    fill(&graph, &mut rows.query([space])?, 6, 4096)?;
    Ok(graph)
}

pub(super) fn persist(db: &Connection, space: &str, dim: usize) -> Result<()> {
    for (bucket, high) in ranges(db, space)? {
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM cells WHERE space=? AND bucket=? AND high=?)",
            params![space, bucket, high],
            |r| r.get::<_, bool>(0),
        )? {
            continue;
        }
        let gen_id = generation(db)?;
        let cells = {
            let mut q = db.prepare(
                "SELECT part,vec FROM vectors WHERE space=? AND part BETWEEN ? AND ? ORDER BY part",
            )?;
            let mut cursor = q.query(params![space, bucket * BUCKET, high])?;
            let mut rows = Vec::new();
            while let Some(r) = cursor.next()? {
                rows.push((r.get(0)?, decode(r.get_ref(1)?.as_blob()?, dim)?));
            }
            if rows.is_empty() {
                continue;
            }
            pack(&rows, dim)?
        };
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
        if generation(&tx)? != gen_id {
            continue;
        }
        tx.execute(
            "DELETE FROM cells WHERE space=? AND bucket=?",
            params![space, bucket],
        )?;
        tx.execute(
            "DELETE FROM graphs WHERE space=? AND bucket=?",
            params![space, bucket],
        )?;
        tx.execute("DELETE FROM routers WHERE space=?", [space])?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO cells(space,bucket,high,center,members,codes) VALUES(?,?,?,?,?,?)",
            )?;
            for c in cells {
                insert.execute(params![space, bucket, high, c.center, c.members, c.codes])?;
            }
        }
        tx.execute("UPDATE state SET generation=generation+1", [])?;
        tx.commit()?;
    }
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM routers WHERE space=?)",
        [space],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let gen_id = generation(db)?;
    let graph = build(db, space, dim)?;
    if graph.size() > 0 {
        db.execute(
            "INSERT OR REPLACE INTO routers SELECT ?,? FROM state WHERE generation=?",
            params![space, save(&graph)?, gen_id],
        )?;
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Router {
    revision: Option<i64>,
    graph: Option<Index>,
    pub(super) pending: Vec<(i64, i64, i64)>,
    leaves: VecDeque<(i64, Vec<u8>, Vec<u8>)>,
}

impl Router {
    pub(super) fn sealed(&self) -> bool {
        self.graph.is_some() && self.pending.is_empty()
    }
    pub(super) fn refresh(&mut self, db: &Connection, space: &str, dim: usize) -> Result<()> {
        let revision = db.query_row("SELECT revision FROM state", [], |r| r.get(0))?;
        if self.revision == Some(revision) {
            return Ok(());
        }
        let mut stmt =
            db.prepare_cached("SELECT bucket,max(high) FROM cells WHERE space=? GROUP BY bucket")?;
        let spans = stmt
            .query_map([space], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<Result<HashMap<_, _>, _>>()?;
        self.pending.clear();
        for (bucket, high) in ranges(db, space)? {
            let after = spans.get(&bucket).copied().unwrap_or(bucket * BUCKET - 1);
            if high > after {
                self.pending.push((bucket, after, high));
            }
        }
        if !spans.is_empty() && self.graph.is_none() {
            self.graph = Some(
                match db
                    .query_row("SELECT graph FROM routers WHERE space=?", [space], |r| {
                        r.get::<_, Vec<u8>>(0)
                    })
                    .optional()?
                {
                    Some(blob) => load(&blob, dim)?,
                    None => build(db, space, dim)?,
                },
            );
        }
        self.revision = Some(revision);
        Ok(())
    }

    pub(super) fn nearest(
        &mut self,
        db: &Connection,
        query: &[f32],
        count: usize,
    ) -> Result<Vec<(i64, f32)>> {
        let Some(graph) = &self.graph else {
            return Ok(Vec::new());
        };
        let mut scored = Vec::new();
        let mut select = db.prepare_cached("SELECT id,members,codes FROM cells WHERE id=?")?;
        for key in graph.search(query, 12)?.keys {
            let id = key as i64;
            let leaf = if let Some(i) = self.leaves.iter().position(|p| p.0 == id) {
                self.leaves.remove(i).unwrap()
            } else {
                select.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            };
            ensure!(
                leaf.1.len() % 8 == 0 && leaf.1.len() / 8 * query.len() == leaf.2.len(),
                "invalid router leaf"
            );
            for (raw, code) in leaf.1.chunks_exact(8).zip(leaf.2.chunks_exact(query.len())) {
                let part = i64::from_le_bytes(raw.try_into().unwrap());
                let mut lanes = [0f32; 8];
                for (a, b) in code.chunks(8).zip(query.chunks(8)) {
                    for i in 0..a.len() {
                        lanes[i] += (a[i] as i8 as f32) * b[i];
                    }
                }
                scored.push((part, lanes.into_iter().sum::<f32>()));
            }
            self.leaves.push_front(leaf);
        }
        self.leaves.truncate(MAX_LEAVES);
        if scored.len() > count {
            scored.select_nth_unstable_by(count, |a, b| b.1.total_cmp(&a.1));
            scored.truncate(count);
        }
        for (_, v) in &mut scored {
            *v = 1. - *v / 255.;
        }
        Ok(scored)
    }
}
