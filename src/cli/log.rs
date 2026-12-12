//! `herdr log`: reads pane recordings made with `herdr --log`. Runs locally;
//! no server is needed.

use std::path::PathBuf;

use crate::recording::ReportFormat;

const USAGE: &str = "usage: herdr log show <file> [--time-format <format>]\n       herdr log report <file>... [--format markdown|json] [--time-format <format>]";

#[derive(Debug, PartialEq, Eq)]
enum LogArgs {
    Show {
        file: PathBuf,
        time_format: Option<String>,
    },
    Report {
        files: Vec<PathBuf>,
        format: ReportFormat,
        time_format: Option<String>,
    },
}

pub(super) fn run_log_command(args: &[String]) -> std::io::Result<i32> {
    let parsed = match parse_log_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            if !message.is_empty() {
                eprintln!("{message}");
            }
            eprintln!("{USAGE}");
            return Ok(2);
        }
    };
    match parsed {
        LogArgs::Show { file, time_format } => {
            match crate::recording::show_file(&file, time_format.as_deref()) {
                Ok(()) => Ok(0),
                Err(err) => {
                    eprintln!("herdr log show: {}: {err}", file.display());
                    Ok(1)
                }
            }
        }
        LogArgs::Report {
            files,
            format,
            time_format,
        } => match crate::recording::report_files(&files, format, time_format.as_deref()) {
            Ok(true) => Ok(0),
            Ok(false) => Ok(1),
            Err(err) => {
                eprintln!("herdr log report: {err}");
                Ok(1)
            }
        },
    }
}

fn parse_log_args(args: &[String]) -> Result<LogArgs, String> {
    let Some((subcommand, rest)) = args.split_first() else {
        return Err(String::new());
    };
    let report = match subcommand.as_str() {
        "show" => false,
        "report" => true,
        other => return Err(format!("unknown log command: {other}")),
    };
    let mut files = Vec::new();
    let mut time_format = None;
    let mut format = None;
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--time-format" => {
                let value = rest.next().ok_or("--time-format needs a value")?;
                time_format = Some(value.clone());
            }
            other if other.starts_with("--time-format=") => {
                time_format = Some(other["--time-format=".len()..].to_owned());
            }
            "--format" if report => {
                let value = rest.next().ok_or("--format needs a value")?;
                format = Some(parse_format(value)?);
            }
            other if report && other.starts_with("--format=") => {
                format = Some(parse_format(&other["--format=".len()..])?);
            }
            other if other.starts_with('-') && other != "-" => {
                return Err(format!("unknown option: {other}"));
            }
            other if report || files.is_empty() => files.push(PathBuf::from(other)),
            other => return Err(format!("unexpected argument: {other}")),
        }
    }
    if report {
        if files.is_empty() {
            return Err("missing recording file".to_owned());
        }
        let format = format.unwrap_or(ReportFormat::Markdown);
        // Why refused: JSON keeps RFC 3339 times for other tools, so the
        // option would be dropped without a word.
        if format == ReportFormat::Json && time_format.is_some() {
            return Err("--time-format applies to markdown only; json uses RFC 3339".to_owned());
        }
        return Ok(LogArgs::Report {
            files,
            format,
            time_format,
        });
    }
    let file = files.pop().ok_or("missing recording file")?;
    Ok(LogArgs::Show { file, time_format })
}

fn parse_format(value: &str) -> Result<ReportFormat, String> {
    match value {
        "markdown" | "md" => Ok(ReportFormat::Markdown),
        "json" => Ok(ReportFormat::Json),
        other => Err(format!("unknown format: {other} (use markdown or json)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn show_takes_a_file_and_an_optional_time_format() {
        assert_eq!(
            parse_log_args(&args(&["show", "a.cast.gz", "--time-format", "hh:mi"])),
            Ok(LogArgs::Show {
                file: "a.cast.gz".into(),
                time_format: Some("hh:mi".into()),
            })
        );
        assert_eq!(
            parse_log_args(&args(&["show", "--time-format=ss", "a.cast.gz"])),
            Ok(LogArgs::Show {
                file: "a.cast.gz".into(),
                time_format: Some("ss".into()),
            })
        );
    }

    #[test]
    fn show_without_a_file_or_with_two_is_rejected() {
        assert!(parse_log_args(&args(&["show"])).is_err());
        assert!(parse_log_args(&args(&["show", "a", "b"])).is_err());
    }

    #[test]
    fn an_unknown_subcommand_or_option_is_rejected() {
        assert!(parse_log_args(&args(&["play", "a"])).is_err());
        assert!(parse_log_args(&args(&["show", "a", "--utc"])).is_err());
        assert!(parse_log_args(&args(&["show", "a", "--format", "json"])).is_err());
    }

    #[test]
    fn report_takes_several_files_a_format_and_a_time_format() {
        assert_eq!(
            parse_log_args(&args(&[
                "report",
                "a.cast.gz",
                "--format",
                "markdown",
                "b.cast.gz",
                "--time-format=hh:mi",
            ])),
            Ok(LogArgs::Report {
                files: vec!["a.cast.gz".into(), "b.cast.gz".into()],
                format: ReportFormat::Markdown,
                time_format: Some("hh:mi".into()),
            })
        );
        assert_eq!(
            parse_log_args(&args(&["report", "a"])),
            Ok(LogArgs::Report {
                files: vec!["a".into()],
                format: ReportFormat::Markdown,
                time_format: None,
            })
        );
    }

    #[test]
    fn report_without_a_file_or_with_an_unknown_format_is_rejected() {
        assert!(parse_log_args(&args(&["report"])).is_err());
        assert!(parse_log_args(&args(&["report", "a", "--format", "html"])).is_err());
        assert!(parse_log_args(&args(&["report", "a", "--format"])).is_err());
        assert!(parse_log_args(&args(&[
            "report",
            "a",
            "--format",
            "json",
            "--time-format",
            "hh:mi"
        ]))
        .is_err());
    }
}
