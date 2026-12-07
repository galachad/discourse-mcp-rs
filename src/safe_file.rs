//! Allow-listed local file reads for uploads (util/safe_local_file.ts).

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};

pub struct SafeLocalFile {
    pub path: PathBuf,
    pub data: Vec<u8>,
}

/// Convert an absolute path or file:// URL to a local path.
pub fn local_path_from_input(input: &str) -> anyhow::Result<PathBuf> {
    let mut path = PathBuf::from(input);
    match url::Url::parse(input) {
        Ok(u) if u.scheme().len() > 1 => {
            if u.scheme() != "file" {
                bail!("Only file:// URLs are accepted for local files");
            }
            path = u
                .to_file_path()
                .map_err(|_| anyhow!("File URL must be absolute"))?;
        }
        _ => {
            if input.to_ascii_lowercase().starts_with("file:") {
                bail!("Invalid URL");
            }
        }
    }
    if !path.is_absolute() {
        bail!("Local file path must be absolute");
    }
    Ok(path)
}

fn within(root: &Path, candidate: &Path) -> bool {
    candidate.starts_with(root)
}

pub fn read_allowed_local_file(
    input: &str,
    roots: Option<&[String]>,
    max_bytes: u64,
) -> anyhow::Result<SafeLocalFile> {
    let requested = local_path_from_input(input)?;
    let allowed = roots.filter(|r| !r.is_empty()).ok_or_else(|| {
        anyhow!("Local file uploads are disabled. Configure --allowed_upload_paths to enable.")
    })?;
    let mut resolved_roots = Vec::new();
    for root in allowed {
        if !Path::new(root).is_absolute() {
            bail!("Allowed upload path must be absolute: {root}");
        }
        let r = std::fs::canonicalize(root)
            .ok()
            .filter(|r| r.is_dir())
            .ok_or_else(|| anyhow!("Cannot access allowed upload directory: {root}"))?;
        resolved_roots.push(r);
    }
    let check = |first: bool| -> anyhow::Result<PathBuf> {
        let resolved = std::fs::canonicalize(&requested).map_err(|e| anyhow!("{e}"))?;
        if !resolved_roots.iter().any(|r| within(r, &resolved)) {
            if first {
                bail!(
                    "File path is outside allowed upload directories: {}",
                    allowed.join(", ")
                );
            }
            bail!("File path changed and is no longer within an allowed upload directory");
        }
        let md = std::fs::metadata(&resolved)?;
        if !md.is_file() {
            bail!("Local upload input must be a regular file");
        }
        if md.len() > max_bytes {
            bail!("File exceeds maximum size of {max_bytes} bytes");
        }
        Ok(resolved)
    };
    check(true)?;
    let resolved = check(false)?;
    let data = std::fs::read(&resolved)?;
    if data.len() as u64 > max_bytes {
        bail!("File exceeds maximum size of {max_bytes} bytes");
    }
    Ok(SafeLocalFile {
        path: resolved,
        data,
    })
}

/// Strict, size-bounded base64 decoder.
pub fn decode_base64(input: &str, max_bytes: usize) -> anyhow::Result<Vec<u8>> {
    let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let re = regex::Regex::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$")
        .unwrap();
    if compact.is_empty() || !re.is_match(&compact) {
        bail!("Invalid base64 data");
    }
    if compact.len() * 3 / 4 > max_bytes + 2 {
        bail!("Decoded file exceeds maximum size of {max_bytes} bytes");
    }
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .map_err(|_| anyhow!("Invalid base64 data"))?;
    if data.len() > max_bytes {
        bail!("Decoded file exceeds maximum size of {max_bytes} bytes");
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_strict() {
        assert_eq!(decode_base64("aGVs bG8=", 10).unwrap(), b"hello");
        assert!(decode_base64("abc", 10).is_err());
        assert!(decode_base64("aGVsbG8=", 2).is_err());
    }

    #[test]
    fn allow_list() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.png");
        std::fs::write(&f, b"x").unwrap();
        let roots = vec![dir.path().to_string_lossy().to_string()];
        assert!(read_allowed_local_file(f.to_str().unwrap(), Some(&roots), 10).is_ok());
        assert!(read_allowed_local_file(f.to_str().unwrap(), None, 10).is_err());
        let other = tempfile::tempdir().unwrap();
        let g = other.path().join("b.png");
        std::fs::write(&g, b"x").unwrap();
        let e = read_allowed_local_file(g.to_str().unwrap(), Some(&roots), 10)
            .err()
            .unwrap();
        assert!(e.to_string().contains("outside allowed"));
        assert!(read_allowed_local_file("relative.png", Some(&roots), 10).is_err());
    }
}
