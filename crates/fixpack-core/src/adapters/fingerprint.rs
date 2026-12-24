//! Cheap fingerprint of every input that affects the analysis result:
//! `mmc-pack.json`, the jar files in the mods directory, the resolved index
//! file and stored AI/user review files. Only metadata (path, size, mtime) is
//! hashed, never file contents, so callers can validate a cached analysis
//! without re-reading jars or indexes.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use super::index;
use super::pack;
use super::review;
use super::sha1::Sha1;

/// Returns a SHA-1 hex digest of the metadata of all analysis inputs.
pub fn analysis_input_fingerprint(path: &Path, index_override: Option<&Path>) -> String {
    let mut hasher = Sha1::new();
    update_bytes(&mut hasher, b"fixpack-analysis-inputs-v1");
    update_path(&mut hasher, path);
    update_file_stamp(&mut hasher, &path.join("mmc-pack.json"));

    match pack::detect_mods_dir(path) {
        Some(mods_dir) => {
            update_bytes(&mut hasher, b"mods-dir");
            update_path(&mut hasher, &mods_dir);
            let mut jars = Vec::new();
            let mut read_error = false;
            match fs::read_dir(&mods_dir) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => {
                                let entry_path = entry.path();
                                if entry_path.is_file() && pack::has_jar_extension(&entry_path) {
                                    jars.push(entry_path);
                                }
                            }
                            Err(_) => read_error = true,
                        }
                    }
                }
                Err(_) => read_error = true,
            }
            jars.sort();
            hasher.update(&[u8::from(read_error)]);
            update_bytes(&mut hasher, &(jars.len() as u64).to_le_bytes());
            for jar in jars {
                update_file_stamp(&mut hasher, &jar);
            }
        }
        None => update_bytes(&mut hasher, b"no-mods-dir"),
    }

    let index_path = index::resolve_index_file(path, index_override);
    match index_path {
        Some(index_path) => {
            update_bytes(&mut hasher, b"index");
            update_file_stamp(&mut hasher, &index_path);
        }
        None => update_bytes(&mut hasher, b"no-index"),
    }

    match review::find_review_file(path) {
        Some(review_path) => {
            update_bytes(&mut hasher, b"review");
            update_file_stamp(&mut hasher, &review_path);
        }
        None => update_bytes(&mut hasher, b"no-review"),
    }

    match review::find_manual_decisions_file(path) {
        Some(manual_path) => {
            update_bytes(&mut hasher, b"manual");
            update_file_stamp(&mut hasher, &manual_path);
        }
        None => update_bytes(&mut hasher, b"no-manual"),
    }

    hasher.finish_hex()
}

fn update_bytes(hasher: &mut Sha1, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn update_path(hasher: &mut Sha1, path: &Path) {
    update_bytes(hasher, path.as_os_str().as_encoded_bytes());
}

fn update_file_stamp(hasher: &mut Sha1, path: &Path) {
    update_path(hasher, path);
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            hasher.update(&[1]);
            hasher.update(&metadata.len().to_le_bytes());
            match metadata.modified() {
                Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
                    Ok(duration) => {
                        hasher.update(&[2]);
                        hasher.update(&duration.as_secs().to_le_bytes());
                        hasher.update(&duration.subsec_nanos().to_le_bytes());
                    }
                    Err(_) => hasher.update(&[3]),
                },
                Err(_) => hasher.update(&[4]),
            }
        }
        _ => hasher.update(&[0]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprint(dir: &Path) -> String {
        analysis_input_fingerprint(dir, None)
    }

    #[test]
    fn fingerprint_changes_when_inputs_change() {
        let temp = tempfile::tempdir().unwrap();
        let pack = temp.path();
        let mods = pack.join("mods");
        fs::create_dir_all(&mods).unwrap();
        let initial = fingerprint(pack);

        fs::write(mods.join("alpha.jar"), b"one").unwrap();
        let with_jar = fingerprint(pack);
        assert_ne!(initial, with_jar);

        fs::write(mods.join("alpha.jar"), b"other contents").unwrap();
        let replaced_jar = fingerprint(pack);
        assert_ne!(with_jar, replaced_jar);

        fs::write(mods.join("notes.txt"), b"not a mod").unwrap();
        let with_note = fingerprint(pack);
        assert_eq!(replaced_jar, with_note);
        fs::remove_file(mods.join("alpha.jar")).unwrap();
        let without_jar = fingerprint(pack);
        assert_ne!(with_note, without_jar);

        fs::write(pack.join("fixpack-index.json"), b"{}").unwrap();
        let with_index = fingerprint(pack);
        assert_ne!(without_jar, with_index);

        let manual_dir = pack.join("config/fixpack");
        fs::create_dir_all(&manual_dir).unwrap();
        fs::write(manual_dir.join("fixpack-overlaps-manual.json"), b"{}").unwrap();
        let with_manual = fingerprint(pack);
        assert_ne!(with_index, with_manual);
        assert_eq!(fingerprint(pack), with_manual);

        fs::write(pack.join("fixpack-overlaps-review.json"), b"{}").unwrap();
        let with_review = fingerprint(pack);
        assert_ne!(with_manual, with_review);
        fs::remove_file(pack.join("fixpack-overlaps-review.json")).unwrap();
        assert_eq!(fingerprint(pack), with_manual);
    }

    #[test]
    fn fingerprint_includes_mmc_pack_and_explicit_index() {
        let temp = tempfile::tempdir().unwrap();
        let pack = temp.path();
        fs::create_dir_all(pack.join("minecraft/mods")).unwrap();
        fs::write(pack.join("mmc-pack.json"), b"{\"components\":[]}").unwrap();
        let initial = analysis_input_fingerprint(pack, None);

        fs::write(pack.join("custom-index.json"), b"{}").unwrap();
        let explicit = analysis_input_fingerprint(pack, Some(&pack.join("custom-index.json")));
        assert_ne!(initial, explicit);

        fs::write(pack.join("mmc-pack.json"), b"{\"components\":[1]}").unwrap();
        let mutated = analysis_input_fingerprint(pack, Some(&pack.join("custom-index.json")));
        assert_ne!(explicit, mutated);
    }
}
