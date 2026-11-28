//! One file's bytes read through `pane.download.*`, for servers without
//! `file.read_bytes` and for files in an ssh host or a container.

use base64::Engine as _;
use herdr::api::schema::PaneDownloadChunk;

/// The largest file shown this way. Why a cap: the bytes are held in memory
/// and decoded as one image.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// A download of one file, collecting its bytes as the chunks arrive.
#[derive(Debug)]
pub struct FileDownload {
    pub id: String,
    /// The next read's sequence number.
    pub seq: u64,
    bytes: Vec<u8>,
}

/// What a chunk means for the download.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Ask for the next part.
    More,
    /// Every byte arrived.
    Done(Vec<u8>),
}

impl FileDownload {
    pub fn new(id: String, declared_bytes: u64) -> Result<Self, String> {
        if declared_bytes > MAX_BYTES {
            return Err(format!(
                "the file exceeds the {} MiB shown here",
                MAX_BYTES / (1024 * 1024)
            ));
        }
        Ok(Self {
            id,
            seq: 0,
            bytes: Vec::new(),
        })
    }

    /// Takes the answer to read `seq`. Records of other entries are
    /// ignored; only one file was asked for.
    pub fn accept(&mut self, chunk: PaneDownloadChunk) -> Result<Step, String> {
        if chunk.seq != self.seq {
            return Err(format!(
                "the download answered part {} instead of {}",
                chunk.seq, self.seq
            ));
        }
        self.seq += 1;
        for record in chunk.records {
            if record.data.is_empty() {
                continue;
            }
            if record.offset != self.bytes.len() as u64 {
                return Err("the download skipped part of the file".into());
            }
            let data = base64::engine::general_purpose::STANDARD
                .decode(record.data)
                .map_err(|error| format!("bad download data: {error}"))?;
            if (self.bytes.len() + data.len()) as u64 > MAX_BYTES {
                return Err("the file grew past the size shown here".into());
            }
            self.bytes.extend_from_slice(&data);
        }
        if chunk.done {
            return Ok(Step::Done(std::mem::take(&mut self.bytes)));
        }
        Ok(Step::More)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use herdr::api::schema::PaneDownloadRecord;

    fn record(offset: u64, data: &[u8]) -> PaneDownloadRecord {
        PaneDownloadRecord {
            path: "a.png".into(),
            entry: None,
            offset,
            data: base64::engine::general_purpose::STANDARD.encode(data),
            last: false,
        }
    }

    fn chunk(seq: u64, records: Vec<PaneDownloadRecord>, done: bool) -> PaneDownloadChunk {
        PaneDownloadChunk {
            seq,
            records,
            done,
            sent_entries: 1,
            sent_bytes: 0,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn chunks_are_joined_in_order_until_done() {
        let mut download = FileDownload::new("d1".into(), 5).unwrap();
        assert_eq!(
            download
                .accept(chunk(0, vec![record(0, b"ab")], false))
                .unwrap(),
            Step::More
        );
        assert_eq!(
            download.accept(chunk(1, Vec::new(), false)).unwrap(),
            Step::More,
            "a heartbeat carries nothing"
        );
        assert_eq!(
            download
                .accept(chunk(2, vec![record(2, b"cde")], false))
                .unwrap(),
            Step::More
        );
        assert_eq!(
            download.accept(chunk(3, Vec::new(), true)).unwrap(),
            Step::Done(b"abcde".to_vec())
        );
    }

    #[test]
    fn a_gap_a_wrong_part_or_a_huge_file_is_an_error() {
        assert!(FileDownload::new("d".into(), MAX_BYTES + 1).is_err());
        let mut download = FileDownload::new("d".into(), 4).unwrap();
        assert!(download.accept(chunk(1, Vec::new(), false)).is_err());
        let mut download = FileDownload::new("d".into(), 4).unwrap();
        assert!(download
            .accept(chunk(0, vec![record(2, b"xy")], false))
            .is_err());
    }
}
