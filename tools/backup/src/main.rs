//! Consistent SQLite snapshot via VACUUM INTO, gzipped, pruned,
//! optional S3/R2 upload hint. Mirrors fondasi Go `scripts/backup`.
//!
//! Usage: `just backup` (or `cargo run -p fondasi-backup -- [db-path] [backup-dir]`)
//!
//! Env: DB_PATH (default ./data/app.db), BACKUP_DIR (default ./backups),
//! BACKUP_KEEP (default 7 daily files), S3_ENDPOINT/S3_BUCKET/S3_ACCESS_KEY/
//! S3_SECRET_KEY/S3_PREFIX (optional upload). Without S3 vars: local snapshot
//! + printed next steps.
//!
//! For continuous replication with lower disk usage,
//! see litestream.example.yml.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn env_or(k: &str, def: &str) -> String {
    std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| def.to_string())
}

fn escape_sql_string(s: &str) -> String {
    s.replace('\'', "''")
}

/// VACUUM INTO a temp file next to the destination (same filesystem).
fn snapshot(db_path: &str, tmp: &Path) -> Result<(), String> {
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| format!("open {db_path}: {e}"))?;
    let sql = format!("VACUUM INTO '{}'", escape_sql_string(&tmp.to_string_lossy()));
    conn.execute_batch(&sql).map_err(|e| {
        let _ = fs::remove_file(tmp);
        format!("vacuum into: {e}")
    })
}

fn gzip_file(src: &Path, dst: &Path) -> Result<(), String> {
    let data = fs::read(src).map_err(|e| format!("read {}: {e}", src.display()))?;
    let out = fs::File::create(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    let mut w = flate2::write::GzEncoder::new(out, flate2::Compression::default());
    w.write_all(&data).map_err(|e| format!("gzip {}: {e}", dst.display()))?;
    w.finish().map_err(|e| format!("gzip finish {}: {e}", dst.display()))?;
    Ok(())
}

fn keep() -> usize {
    std::env::var("BACKUP_KEEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(7)
}

/// Prune `app-*.db.gz` down to the newest `keep` files. Returns pruned names.
fn prune(dir: &Path, keep: usize) -> Vec<String> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name().is_some_and(|n| {
                        let n = n.to_string_lossy();
                        n.starts_with("app-") && n.ends_with(".db.gz")
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    let mut pruned = Vec::new();
    while entries.len() > keep {
        let oldest = entries.remove(0);
        if fs::remove_file(&oldest).is_ok() {
            pruned.push(oldest.to_string_lossy().into_owned());
        }
    }
    pruned
}

/// Upload is left to aws-cli/rclone so the binary stays dependency-free.
fn maybe_upload(dst: &Path) {
    let (endpoint, bucket) = (
        std::env::var("S3_ENDPOINT").unwrap_or_default(),
        std::env::var("S3_BUCKET").unwrap_or_default(),
    );
    if endpoint.is_empty() || bucket.is_empty() {
        println!("S3 not configured (S3_ENDPOINT/S3_BUCKET empty): local snapshot only.");
        println!("Upload manually or set S3_* + run: aws s3 cp {} s3://{bucket}/", dst.display());
        println!("For continuous replication see litestream.example.yml.");
        return;
    }
    let prefix = env_or("S3_PREFIX", "fondasi/");
    println!(
        "Upload with: aws --endpoint-url {endpoint} s3 cp {} s3://{bucket}/{prefix}{}",
        dst.display(),
        dst.file_name().unwrap_or_default().to_string_lossy()
    );
    println!("(Install aws-cli or rclone; credentials via S3_ACCESS_KEY/S3_SECRET_KEY env.)");
}

fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // YYYYMMDD-HHMMSS in UTC without a date crate.
    let mut y = 1970u64;
    let mut days = secs / 86400;
    let rem = secs % 86400;
    let ss = rem % 60;
    let mm = (rem / 60) % 60;
    let hh = rem / 3600;
    let leap = |y: u64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    while days >= (if leap(y) { 366 } else { 365 }) {
        days -= if leap(y) { 366 } else { 365 };
        y += 1;
    }
    let ml = [31, if leap(y) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let (mut m, mut d) = (1u64, 1u64);
    for (i, len) in ml.iter().enumerate() {
        if days < *len {
            m = i as u64 + 1;
            d = days + 1;
            break;
        }
        days -= len;
    }
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

fn run(db_path: &str, dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(".tmp-{}.db", stamp()));
    let dst = dir.join(format!("app-{}.db.gz", stamp()));
    snapshot(db_path, &tmp)?;
    if let Err(e) = gzip_file(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    let _ = fs::remove_file(&tmp);
    println!("backup: {}", dst.display());
    for p in prune(dir, keep()) {
        println!("pruned: {p}");
    }
    maybe_upload(&dst);
    Ok(dst)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let db_path = args.get(1).cloned().unwrap_or_else(|| env_or("DB_PATH", "./data/app.db"));
    let dir = args.get(2).cloned().unwrap_or_else(|| env_or("BACKUP_DIR", "./backups"));
    if let Err(e) = run(&db_path, Path::new(&dir)) {
        eprintln!("backup: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn test_db(dir: &Path) -> PathBuf {
        let p = dir.join("app.db");
        let conn = rusqlite::Connection::open(&p).unwrap();
        conn.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT); INSERT INTO t(v) VALUES('hello');")
            .unwrap();
        p
    }

    #[test]
    fn snapshot_gzip_and_prune_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db(dir.path());
        let out = dir.path().join("backups");
        fs::create_dir_all(&out).unwrap();
        // seed 3 old snapshots + run 1 backup with BACKUP_KEEP=1
        std::env::set_var("BACKUP_KEEP", "1");
        for name in ["app-20200101-000000.db.gz", "app-20200102-000000.db.gz", "app-20200103-000000.db.gz"] {
            fs::write(out.join(name), b"old").ok();
        }
        let dst = run(db.to_str().unwrap(), &out).unwrap();
        assert!(dst.is_file());
        // gzip magic + sqlite header after decode
        let mut gz = flate2::read::GzDecoder::new(fs::File::open(&dst).unwrap());
        let mut raw = Vec::new();
        gz.read_to_end(&mut raw).unwrap();
        assert!(raw.starts_with(b"SQLite format 3\0"), "snapshot must be a sqlite db");
        assert!(raw.windows(5).any(|w| w == b"hello"), "snapshot must carry the data");
        // only the newest remains
        let mut names: Vec<String> = fs::read_dir(&out)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".db.gz"))
            .collect();
        names.sort();
        assert_eq!(names.len(), 1);
        assert!(!names[0].starts_with("app-202001"), "{names:?}");
        std::env::remove_var("BACKUP_KEEP");
    }

    #[test]
    fn escape_sql_string_doubles_quotes() {
        assert_eq!(escape_sql_string("a'b"), "a''b");
        assert_eq!(escape_sql_string("plain"), "plain");
    }

    #[test]
    fn missing_db_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(run("/no/such.db", dir.path()).is_err());
    }
}
