use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{TaskResult, VerificationDTO};

const FILE: &str = "last_verification.json";

/// Remembers the last verification when the service starts again
///
/// Without it, a service that starts every few days would never verify anything, and would forget what was damaged.
pub struct VerificationFile {
    path: PathBuf,
}

impl VerificationFile {
    pub fn new(folder: &Path) -> VerificationFile {
        VerificationFile {
            path: folder.join(FILE),
        }
    }

    /// Nothing if there is no file, or if it can not be understood. Then it is verified again
    pub fn load(&self) -> Option<TaskResult<VerificationDTO>> {
        let content = fs::read(&self.path).ok()?;

        serde_json::from_slice(&content).ok()
    }

    pub fn save(&self, result: &TaskResult<VerificationDTO>) -> io::Result<()> {
        // With another name first, so there is never half a file
        let temporary = self.path.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec(result)?)?;

        fs::rename(&temporary, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn should_remember_the_result() {
        let folder = TempDir::new().unwrap();
        let file = VerificationFile::new(folder.path());
        assert_eq!(file.load(), None);

        let result = TaskResult {
            finished_at: 1_798_156_800.5,
            seconds: 2.5,
            report: Some(VerificationDTO {
                is_fine: false,
                checked_chunks: 10,
                differences: 2,
                longest_chain: 1,
                damaged_chunks: 1,
                damaged_blobs: vec!["a".to_string()],
            }),
        };
        file.save(&result).unwrap();
        assert_eq!(file.load(), Some(result));

        fs::write(folder.path().join(FILE), b"{\"finishedAt\":").unwrap();
        assert_eq!(file.load(), None);
    }
}
