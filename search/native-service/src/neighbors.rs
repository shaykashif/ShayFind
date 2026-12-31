//! Encrypted, bounded USearch graphs and full-precision reranking. Graphs are
//! disposable accelerators. Vectors in the catalog remain the source of truth.
use anyhow::{Context, Result, ensure};
use shay_store::rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use std::collections::{HashMap, VecDeque};
use usearch::{Index, IndexOptions, MetricKind, ScalarKind};

#[path = "neighbors/routing.rs"]
mod routing;

const BUCKET: i64 = 32768;
const THRESHOLD: i64 = 65536;

fn generation(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT generation FROM state", [], |r| r.get(0))?)
}

pub(crate) fn decode(bytes: &[u8], dim: usize) -> Result<Vec<f32>> {
    ensure!(bytes.len() == dim * 4, "vector dimensions changed");
    Ok(bytes
        .chunks_exact(4)
        .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
        .collect())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let mut lanes = [0f32; 8];
    for (x, y) in a.chunks(8).zip(b.chunks(8)) {
        for i in 0..x.len() {
            lanes[i] += x[i] * y[i];
        }
    }
    lanes.into_iter().sum()
}

// Avoid a GROUP BY over the vector table: both boundaries come from the
// primary key, even for sparse buckets left behind by folder removal.
fn ranges(db: &Connection, space: &str) -> Result<Vec<(i64, i64)>> {
    let mut next = db.prepare_cached(
        "SELECT part FROM vectors WHERE space=? AND part>=? ORDER BY part LIMIT 1",
    )?;
    let mut end = db.prepare_cached(
        "SELECT part FROM vectors WHERE space=? AND part<? ORDER BY part DESC LIMIT 1",
    )?;
    let mut low = 0i64;
    let mut out = Vec::new();
    while let Some(first) = next
        .query_row(params![space, low], |r| r.get::<_, i64>(0))
        .optional()?
    {
        let bucket = first / BUCKET;
        low = (bucket + 1)
            .checked_mul(BUCKET)
            .context("invalid part ID")?;
        if let Some(high) = end
            .query_row(params![space, low], |r| r.get::<_, i64>(0))
            .optional()?
        {
            out.push((bucket, high));
        }
    }
    Ok(out)
}

fn empty(dim: usize) -> Result<Index> {
    ensure!(dim > 0 && dim <= 4096, "invalid embedding width");
    Ok(Index::new(&IndexOptions {
        dimensions: dim,
        metric: MetricKind::Cos,
        quantization: ScalarKind::I8,
        connectivity: 12,
        expansion_add: 64,
        expansion_search: 96,
        multi: false,
    })?)
}

fn save(index: &Index) -> Result<Vec<u8>> {
    let mut blob = vec![0u8; index.serialized_length()];
    index.save_to_buffer(&mut blob)?;
    Ok(blob)
}

fn load(blob: &[u8], dim: usize) -> Result<Index> {
    let info = Index::metadata_from_buffer(blob)?;
    ensure!(
        info.dimensions == dim as u64
            && info.metric == MetricKind::Cos
            && info.quantization == ScalarKind::I8
            && !info.multi,
        "unsupported graph encoding"
    );
    let index = empty(dim)?;
    index.load_from_buffer(blob)?;
    Ok(index)
}

// Keep database work on the caller's connection. Only the in-memory graph
// sees parallel insertions, with one worker slot per thread.
fn append(index: &Index, rows: &[(i64, Vec<f32>)], threads: usize) -> Result<()> {
    let n = rows.len();
    if n == 0 {
        return Ok(());
    }
    let size = index.size() + n;
    if index.capacity() < size {
        index.reserve_capacity_and_threads(size.next_power_of_two(), threads)?;
    }
    let add = |batch: &[(i64, Vec<f32>)]| -> Result<()> {
        for (id, v) in batch {
            index.add(*id as u64, v)?;
        }
        Ok(())
    };
    if n < 64 {
        return add(rows);
    }
    std::thread::scope(|s| {
        let workers: Vec<_> = rows
            .chunks(n.div_ceil(threads))
            .map(|chunk| s.spawn(move || add(chunk)))
            .collect();
        for handle in workers {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("graph worker failed"))??;
        }
        Ok(())
    })
}

fn fill(
    index: &Index,
    cursor: &mut shay_store::rusqlite::Rows<'_>,
    threads: usize,
    limit: usize,
) -> Result<Option<i64>> {
    let mut high = None;
    let mut batch = Vec::new();
    while let Some(r) = cursor.next()? {
        let key: i64 = r.get(0)?;
        let v = decode(r.get_ref(1)?.as_blob()?, index.dimensions())?;
        batch.push((key, v));
        high = Some(key);
        if batch.len() == limit {
            append(index, &batch, threads)?;
            batch.clear();
        }
    }
    append(index, &batch, threads)?;
    Ok(high)
}

struct Segment {
    space: String,
    bucket: i64,
    high: i64,
    index: Index,
}

impl Segment {
    // after is the end of an already-routed prefix, if any.
    fn new(db: &Connection, space: &str, dim: usize, bucket: i64, after: i64) -> Result<Self> {
        let previous = if after < bucket * BUCKET {
            db.query_row(
                "SELECT high,graph FROM graphs WHERE space=? AND bucket=?",
                params![space, bucket],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?
        } else {
            None
        };
        let (high, index) = match previous {
            Some((high, blob)) => (high, load(&blob, dim)?),
            None => (after, empty(dim)?),
        };
        Ok(Self {
            space: space.to_owned(),
            bucket,
            high,
            index,
        })
    }

    fn extend(&mut self, db: &Connection, through: i64) -> Result<()> {
        if self.high >= through {
            return Ok(());
        }
        let mut stmt = db.prepare_cached(
            "SELECT part,vec FROM vectors WHERE space=? AND part>? AND part<=? ORDER BY part",
        )?;
        let mut rows = stmt.query(params![&self.space, self.high, through])?;
        if let Some(high) = fill(&self.index, &mut rows, 4, 2048)? {
            self.high = high;
        }
        Ok(())
    }
}

fn persist_small(db: &Connection, space: &str, dim: usize) -> Result<()> {
    for (bucket, high) in ranges(db, space)? {
        let saved: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM graphs WHERE space=? AND bucket=? AND high=?)",
            params![space, bucket, high],
            |r| r.get(0),
        )?;
        if saved {
            continue;
        }
        let gen_id = generation(db)?;
        let mut seg = Segment::new(db, space, dim, bucket, bucket * BUCKET - 1)?;
        seg.extend(db, high)?;
        if seg.index.size() > 0 {
            db.execute(
                "INSERT OR REPLACE INTO graphs SELECT ?,?,?,? FROM state WHERE generation=?",
                params![space, bucket, seg.high, save(&seg.index)?, gen_id],
            )?;
        }
    }
    Ok(())
}

/// Call after an index update, outside an open transaction. No plaintext
/// index files are created. The generation check rejects obsolete snapshots.
pub fn persist(db: &Connection) -> Result<()> {
    persist_at(db, THRESHOLD)
}

fn persist_at(db: &Connection, threshold: i64) -> Result<()> {
    for space in ["text", "visual"] {
        let dim = db
            .query_row(
                "SELECT length(vec)/4 FROM vectors WHERE space=? LIMIT 1",
                [space],
                |r| r.get::<_, u32>(0),
            )
            .optional()?;
        let Some(dim) = dim else { continue };
        let dim = dim as usize;
        ensure!((1..=4096).contains(&dim), "invalid embedding width");
        let routed = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM cells WHERE space=?)
            OR EXISTS(SELECT 1 FROM vectors WHERE space=? LIMIT 1 OFFSET ?)",
            params![space, space, threshold - 1],
            |r| r.get::<_, bool>(0),
        )?;
        if routed {
            routing::persist(db, space, dim)?;
        } else {
            persist_small(db, space, dim)?;
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct Neighbors {
    generation: Option<i64>,
    segments: VecDeque<Segment>,
    routers: HashMap<String, routing::Router>,
}

impl Neighbors {
    pub fn search(
        &mut self,
        db: &Connection,
        space: &str,
        query: &[f32],
        count: usize,
    ) -> Result<Vec<(i64, f64)>> {
        if count == 0 {
            return Ok(vec![]);
        }
        let gen_id = generation(db)?;
        if self.generation != Some(gen_id) {
            self.segments.clear();
            self.routers.clear();
            self.generation = Some(gen_id);
        }
        let dim = query.len();
        ensure!((1..=4096).contains(&dim), "invalid query width");
        let router = self.routers.entry(space.to_owned()).or_default();
        router.refresh(db, space, dim)?;
        let mut scores = router.nearest(db, query, 2 * count)?;
        for &(bucket, after, high) in &router.pending {
            let cached = self
                .segments
                .iter()
                .position(|s| s.space == space && s.bucket == bucket);
            let mut seg = if let Some(n) = cached {
                self.segments.remove(n).unwrap()
            } else {
                Segment::new(db, space, dim, bucket, after)?
            };
            seg.extend(db, high)?;
            if seg.index.size() > 0 {
                let m = seg.index.search(query, count * 2)?;
                scores.extend(m.keys.into_iter().map(|k| k as i64).zip(m.distances));
            }
            self.segments.push_front(seg);
            self.segments.truncate(6);
        }
        if scores.is_empty() {
            return Ok(vec![]);
        }
        scores.sort_by(|a, b| a.1.total_cmp(&b.1));
        scores.truncate(if router.sealed() {
            count + count / 2
        } else {
            count * 2
        });
        let marks = vec!["?"; scores.len()].join(",");
        let mut stmt = db.prepare_cached(&format!(
            "SELECT part,vec FROM vectors WHERE space=? AND part IN ({marks}) ORDER BY part"
        ))?;
        let mut rows = stmt.query(params_from_iter(
            std::iter::once(&space as &dyn shay_store::rusqlite::ToSql).chain(
                scores
                    .iter()
                    .map(|p| &p.0 as &dyn shay_store::rusqlite::ToSql),
            ),
        ))?;
        let mut exact = Vec::with_capacity(scores.len());
        while let Some(r) = rows.next()? {
            let v = decode(r.get_ref(1)?.as_blob()?, dim)?;
            exact.push((r.get(0)?, dot(&v, query) as f64));
        }
        exact.sort_by(|a, b| b.1.total_cmp(&a.1));
        exact.truncate(count);
        Ok(exact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Result<Connection> {
        let db = Connection::open_in_memory()?;
        let schema = include_str!("../../catalog.py")
            .split_once("SCHEMA = \"\"\"")
            .and_then(|(_, tail)| tail.split_once("\"\"\""))
            .map(|(schema, _)| schema)
            .context("release catalog schema")?;
        db.execute_batch("PRAGMA foreign_keys=ON")?;
        db.execute_batch(schema)?;
        db.execute_batch("INSERT INTO state(id,model) VALUES(1,'mini');
          INSERT INTO folders VALUES(1,'test');
          INSERT INTO files VALUES(1,1,'sample.md','sample.md','sample.md','document','md',0,0,NULL,'sample',1);")?;
        Ok(db)
    }

    #[test]
    #[ignore = "Invoked by ann/check.py against a generated temporary SQLCipher profile"]
    fn graph_exchange() -> Result<()> {
        let home = std::path::PathBuf::from(
            std::env::var_os("SHAYFIND_ANN_TEST")
                .context("Run ann/check.py to generate a disposable catalog")?,
        );
        ensure!(
            home.canonicalize()?
                .starts_with(std::env::temp_dir().canonicalize()?)
                && home
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|p| p.to_str())
                    .is_some_and(|name| name.starts_with("ShayFind-ANN-")),
            "Expected a generated catalog"
        );
        let (write, queries): (bool, Vec<Vec<f32>>) =
            serde_json::from_slice(&std::fs::read(home.join("queries.json"))?)?;
        let db = shay_store::connect(&home, false)?;
        if write {
            persist(&db)?
        }
        let mut ann = Neighbors::default();
        let mut output = Vec::new();
        for q in queries {
            output.push(ann.search(&db, "text", &q, 90)?);
        }
        std::fs::write(home.join("results.json"), serde_json::to_vec(&output)?)?;
        Ok(())
    }

    fn query(i: i64) -> Vec<f32> {
        let mut v: Vec<_> = (1..=32).map(|j| ((i * j) as f64).sin() as f32).collect();
        let norm = dot(&v, &v).sqrt();
        for x in &mut v {
            *x /= norm;
        }
        v
    }
    fn insert(db: &Connection, i: i64) -> Result<()> {
        db.execute("INSERT INTO parts(id,file,body) VALUES(?,1,'vector')", [i])?;
        let bytes: Vec<u8> = query(i).into_iter().flat_map(f32::to_le_bytes).collect();
        db.execute("INSERT INTO vectors VALUES(?,'text',?)", params![i, bytes])?;
        Ok(())
    }
    fn find(db: &Connection, ann: &mut Neighbors, i: i64) -> Result<()> {
        let hits = ann.search(db, "text", &query(i), 5)?;
        assert_eq!(hits[0].0, i);
        assert!((hits[0].1 - 1.0).abs() < 1e-5);
        Ok(())
    }

    #[test]
    fn sparse_segments_append_forget_and_reopen() -> Result<()> {
        let db = db()?;
        let mut ann = Neighbors::default();
        let remote = 3 * BUCKET + 1;
        for i in [1, 3, remote] {
            insert(&db, i)?;
        }
        persist(&db)?;
        find(&db, &mut ann, remote)?;
        assert_eq!(ann.segments.len(), 2);
        insert(&db, 4)?;
        find(&db, &mut ann, 4)?;
        persist(&db)?;
        find(&db, &mut Neighbors::default(), 4)?;
        db.execute("DELETE FROM parts WHERE id=?", [remote])?;
        let hits = ann.search(&db, "text", &query(remote), 5)?;
        assert_eq!(hits.len(), 3);
        assert!(!hits.iter().any(|p| p.0 == remote));
        db.execute("DELETE FROM folders", [])?;
        assert!(ann.search(&db, "text", &query(4), 5)?.is_empty());
        Ok(())
    }

    #[test]
    fn promote_to_cells_search_unsealed_tail_and_backfill() -> Result<()> {
        let db = db()?;
        let mut ann = Neighbors::default();
        for i in 1..25 {
            insert(&db, i)?;
        }
        persist_at(&db, 32)?;
        find(&db, &mut ann, 11)?;
        for i in 26..515 {
            insert(&db, i)?;
        }
        persist_at(&db, 32)?;
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM graphs", [], |r| r.get::<_, i64>(0))?,
            0
        );
        assert_eq!(
            db.query_row("SELECT SUM(length(members)/8) FROM cells", [], |r| r
                .get::<_, i64>(0))?,
            513
        );
        find(&db, &mut ann, 163)?;
        assert!(ann.segments.is_empty());
        insert(&db, 515)?;
        find(&db, &mut ann, 515)?;
        insert(&db, 25)?;
        find(&db, &mut ann, 25)?;
        persist_at(&db, 32)?;
        find(&db, &mut Neighbors::default(), 515)?;
        db.execute("DELETE FROM folders", [])?;
        assert!(ann.search(&db, "text", &query(515), 5)?.is_empty());
        Ok(())
    }
}
