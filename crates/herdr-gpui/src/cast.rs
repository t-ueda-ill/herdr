//! asciicast v2 recordings, plain or gzip-compressed as `herdr --log`
//! writes them, read into the events a player replays.
use std::io::Read as _;

/// One recorded change the player replays.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Output written to the terminal.
    Output(String),
    /// The terminal changed size.
    Resize { width: u16, height: u16 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cast {
    pub width: u16,
    pub height: u16,
    /// Events in time order, seconds from the start. Input is left out.
    pub events: Vec<(f64, Event)>,
    /// Markers (`"m"`), shown on the seek bar.
    pub markers: Vec<(f64, String)>,
    pub duration: f64,
}

/// Most bytes a compressed recording may expand to. The download limit
/// bounds only what is fetched, and gzip can expand that a thousandfold.
pub const MAX_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;

/// Reads a recording from bytes, decompressing a gzip one first.
pub fn read(bytes: &[u8]) -> Result<Cast, String> {
    read_within(bytes, MAX_DECOMPRESSED_BYTES)
}

/// [`read`], refusing a gzip recording that expands past `limit` bytes.
fn read_within(bytes: &[u8], limit: u64) -> Result<Cast, String> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut text = Vec::new();
        // Why one byte past the limit: reading exactly `limit` cannot tell
        // a file of that size from a larger one. Why bytes, not a string:
        // the cut can fall inside a character.
        flate2::read::MultiGzDecoder::new(bytes)
            .take(limit + 1)
            .read_to_end(&mut text)
            .map_err(|error| format!("cannot decompress the recording: {error}"))?;
        if text.len() as u64 > limit {
            return Err(format!(
                "the recording is larger than {} MiB once decompressed",
                limit.div_ceil(1024 * 1024)
            ));
        }
        let text = String::from_utf8(text)
            .map_err(|_| "the decompressed recording is not UTF-8".to_owned())?;
        parse(&text)
    } else {
        parse(&String::from_utf8_lossy(bytes))
    }
}

/// A recorded width or height kept to what the player draws. Why bounded:
/// the emulator allocates the whole grid, and a few bytes of a recording
/// could otherwise ask for billions of cells.
fn screen_size(value: u64) -> u16 {
    value.clamp(1, 1000) as u16
}

/// Reads an asciicast v2 text: a header line, then one event per line.
pub fn parse(text: &str) -> Result<Cast, String> {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let header: serde_json::Value = lines
        .next()
        .ok_or("the recording is empty")
        .and_then(|line| serde_json::from_str(line).map_err(|_| "the header is not JSON"))?;
    if header.get("version").and_then(serde_json::Value::as_u64) != Some(2) {
        return Err("only asciicast version 2 is supported".into());
    }
    let size = |key: &str| {
        header
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .map(screen_size)
            .ok_or_else(|| format!("the header has no {key}"))
    };
    let (width, height) = (size("width")?, size("height")?);
    let mut events = Vec::new();
    let mut markers = Vec::new();
    let mut duration: f64 = 0.0;
    for line in lines {
        // Why skipped rather than refused: a recording still being written
        // can end in half a line.
        let Ok((time, code, data)) = serde_json::from_str::<(f64, String, String)>(line) else {
            continue;
        };
        let time = time.max(duration);
        duration = time;
        match code.as_str() {
            "o" => events.push((time, Event::Output(data))),
            "m" => markers.push((time, data)),
            "r" => {
                if let Some((w, h)) = data.split_once('x') {
                    if let (Ok(width), Ok(height)) = (w.trim().parse(), h.trim().parse()) {
                        events.push((
                            time,
                            Event::Resize {
                                width: screen_size(width),
                                height: screen_size(height),
                            },
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Cast {
        width,
        height,
        events,
        markers,
        duration,
    })
}

/// How many events have happened at `time`.
pub fn events_until(cast: &Cast, time: f64) -> usize {
    cast.events.partition_point(|(at, _)| *at <= time)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    const SAMPLE: &str = concat!(
        r#"{"version": 2, "width": 80, "height": 24}"#,
        "\n",
        r#"[0.5, "o", "hello\r\n"]"#,
        "\n",
        r#"[0.7, "i", "x"]"#,
        "\n",
        r#"[1.0, "m", "build"]"#,
        "\n",
        r#"[1.5, "r", "100x30"]"#,
        "\n",
        r#"[2.25, "o", "\u001b[1mbye"]"#,
        "\n",
        r#"[3.0, "o", "trunc"#,
    );

    #[test]
    fn reads_output_resizes_and_markers_and_leaves_out_input() {
        let cast = parse(SAMPLE).expect("valid");
        assert_eq!((cast.width, cast.height), (80, 24));
        assert_eq!(
            cast.events,
            [
                (0.5, Event::Output("hello\r\n".into())),
                (
                    1.5,
                    Event::Resize {
                        width: 100,
                        height: 30
                    }
                ),
                (2.25, Event::Output("\u{1b}[1mbye".into())),
            ]
        );
        assert_eq!(cast.markers, [(1.0, "build".to_owned())]);
        assert_eq!(cast.duration, 2.25);
        assert_eq!(events_until(&cast, 0.0), 0);
        assert_eq!(events_until(&cast, 1.5), 2);
        assert_eq!(events_until(&cast, 9.0), 3);
    }

    #[test]
    fn reads_gzip_with_several_members() {
        let mut bytes = Vec::new();
        for part in SAMPLE.split_inclusive('\n').collect::<Vec<_>>().chunks(3) {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(part.concat().as_bytes()).expect("write");
            bytes.extend(encoder.finish().expect("finish"));
        }
        assert_eq!(read(&bytes), parse(SAMPLE));
        assert_eq!(read(SAMPLE.as_bytes()), parse(SAMPLE));
    }

    #[test]
    fn refuses_a_recording_that_decompresses_past_the_limit() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(SAMPLE.as_bytes()).expect("write");
        let bytes = encoder.finish().expect("finish");
        let error = read_within(&bytes, SAMPLE.len() as u64 - 1).expect_err("over the limit");
        assert!(error.contains("larger than"), "{error}");
        assert_eq!(read_within(&bytes, SAMPLE.len() as u64), parse(SAMPLE));
    }

    #[test]
    fn resizes_keep_to_the_sizes_a_header_may_give() {
        let text = "{\"version\": 2, \"width\": 80, \"height\": 24}\n[0.5, \"r\", \"65535x0\"]\n";
        let cast = parse(text).expect("valid");
        assert_eq!(
            cast.events,
            [(
                0.5,
                Event::Resize {
                    width: 1000,
                    height: 1
                }
            )]
        );
    }

    #[test]
    fn refuses_other_versions_and_empty_text() {
        assert!(parse("").is_err());
        assert!(parse(r#"{"version": 3, "term": {"cols": 80, "rows": 24}}"#).is_err());
        assert!(parse("not json").is_err());
    }
}
