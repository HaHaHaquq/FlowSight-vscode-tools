use crate::types::FileSymbolSummary;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const CACHE_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceCacheBlob {
    pub version: u32,
    pub defines_hash: [u8; 32],
    pub files: HashMap<String, FileSymbolSummary>,
}

pub fn default_cache_dir(storage_dir: Option<&Path>, workspace_root: &Path) -> PathBuf {
    let mut hasher = blake3::Hasher::new();
    hasher.update(workspace_root.to_string_lossy().as_bytes());
    let ws_hex = &hasher.finalize().to_hex()[..16];

    if let Some(sd) = storage_dir {
        sd.join("flowsight_cache").join(ws_hex)
    } else if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".cache").join("flowsight").join(ws_hex)
    } else {
        std::env::temp_dir().join("flowsight_cache").join(ws_hex)
    }
}

pub fn file_mtime_and_size(path: &Path) -> (u128, u64) {
    match fs::metadata(path) {
        Ok(meta) => {
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (mtime_ns, meta.len())
        }
        Err(_) => (0, 0),
    }
}

pub fn blake3_bytes(data: &[u8]) -> [u8; 32] {
    *blake3::hash(data).as_bytes()
}

pub fn hash_defines(defines: &[(String, Option<String>)]) -> [u8; 32] {
    let mut sorted = defines.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = blake3::Hasher::new();
    for (k, v) in sorted {
        h.update(k.as_bytes());
        h.update(b"=");
        if let Some(val) = v {
            h.update(val.as_bytes());
        }
        h.update(b"\n");
    }
    *h.finalize().as_bytes()
}

pub fn load_cache(cache_dir: &Path, expected_defines_hash: [u8; 32]) -> HashMap<String, FileSymbolSummary> {
    let cache_file = cache_dir.join("index_v1.bin");
    let Ok(bytes) = fs::read(&cache_file) else {
        return HashMap::new();
    };
    let Ok(blob) = bincode::deserialize::<WorkspaceCacheBlob>(&bytes) else {
        return HashMap::new();
    };
    if blob.version != CACHE_FORMAT_VERSION || blob.defines_hash != expected_defines_hash {
        return HashMap::new();
    }
    blob.files
}

pub fn save_cache(
    cache_dir: &Path,
    defines_hash: [u8; 32],
    files: &HashMap<String, FileSymbolSummary>,
) -> Result<(), String> {
    fs::create_dir_all(cache_dir).map_err(|e| format!("Failed to create cache dir: {}", e))?;
    let blob = WorkspaceCacheBlob {
        version: CACHE_FORMAT_VERSION,
        defines_hash,
        files: files.clone(),
    };
    let encoded =
        bincode::serialize(&blob).map_err(|e| format!("Failed to serialize cache: {}", e))?;
    let cache_file = cache_dir.join("index_v1.bin");
    let tmp_file = cache_dir.join("index_v1.bin.tmp");
    fs::write(&tmp_file, encoded).map_err(|e| format!("Failed to write tmp cache: {}", e))?;
    fs::rename(&tmp_file, &cache_file)
        .map_err(|e| format!("Failed to commit cache file: {}", e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast_parser::parse_file_summary;

    #[test]
    fn test_incremental_cache_roundtrip_and_hit() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("cache");
        let code = "int foo(int x) { return x + 1; }\n";
        let hash = blake3_bytes(code.as_bytes());
        let sum = parse_file_summary(
            "foo.c",
            Path::new("/tmp/foo.c"),
            code,
            12345,
            code.len() as u64,
            hash,
            &HashMap::new(),
            false,
            &HashMap::new(),
            &HashMap::new(),
        );
        let mut map = HashMap::new();
        map.insert("foo.c".to_string(), sum);
        let def_hash = hash_defines(&[]);
        save_cache(&cache_dir, def_hash, &map).unwrap();

        let loaded = load_cache(&cache_dir, def_hash);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.get("foo.c").unwrap().content_hash, hash);
    }
}
