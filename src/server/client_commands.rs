use std::io;
use std::sync::mpsc;

use tokio::sync::mpsc as tokio_mpsc;

use crate::api::schema::{ErrorBody, ErrorResponse, Method};

use super::client_transport::ServerEvent;

pub(crate) const MAX_ENDPOINT_COMMAND_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_ENDPOINT_BOOT_ID_BYTES: usize = 128;
pub(crate) const MAX_ENDPOINT_REQUEST_ID_BYTES: usize = 128;
const ENDPOINT_RESPONSE_CHUNK_BYTES: usize = 512 * 1024;

pub(crate) fn supported_client_shell_method_names() -> &'static [&'static str] {
    crate::api::schema::operations::client_shell_method_names()
}

/// Advertised only where `crate::platform::FILE_VIEWER_SUPPORTED` holds.
const FILE_VIEWER_METHODS: [&str; 10] = [
    "directory.index",
    "directory.list",
    "file.read",
    "files.cancel",
    "files.operate",
    "files.plan",
    "files.replace",
    "files.search",
    "files.stat",
    "pane.open_editor",
];

/// Advertised only where `crate::platform::FILE_OPEN_AT_LINE_SUPPORTED` holds.
const FILE_OPEN_AT_LINE_METHODS: [&str; 1] = ["pane.open_file"];

/// Advertised only where `crate::platform::OFFHOST_FILE_VIEWER_SUPPORTED` holds.
const OFFHOST_FILE_VIEWER_METHODS: [&str; 4] = [
    "pane.directory.index",
    "pane.directory.list",
    "pane.directory.open_editor",
    "pane.file.read",
];

/// Advertised with the off-host file viewer. Why not in
/// `OFFHOST_FILE_VIEWER_METHODS`: that list is also the frozen off-host shape set.
const OFFHOST_DETAILS_METHODS: [&str; 2] = ["pane.directory.open_file", "pane.file.stat"];

/// Advertised with the file viewer. Why not in `FILE_VIEWER_METHODS`: that
/// list is also the frozen file viewer shape set.
const FILE_INSIGHT_METHODS: [&str; 3] = ["file.diff", "file.read_bytes", "files.git_status"];

/// Advertised with the off-host file viewer, for the same reason kept apart
/// from `OFFHOST_FILE_VIEWER_METHODS`.
const OFFHOST_WRITE_METHODS: [&str; 1] = ["pane.file.write"];

/// A client's program on a file: the host method with the file viewer, the
/// pane one with the off-host file viewer.
const OPEN_FILE_WITH_METHOD: &str = "pane.open_file_with";
const OFFHOST_OPEN_FILE_WITH_METHOD: &str = "pane.directory.open_file_with";

/// What the endpoint welcome advertises. Why not shrink
/// `supported_client_shell_method_names` instead: method shapes are frozen on
/// every platform. A client treats an unadvertised method as missing and
/// disables only that action, instead of opening a view the host cannot fill.
pub(crate) fn advertised_client_shell_method_names() -> &'static [&'static str] {
    static NAMES: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
        advertised_method_names(
            crate::platform::FILE_VIEWER_SUPPORTED,
            crate::platform::OFFHOST_FILE_VIEWER_SUPPORTED,
            crate::platform::FILE_OPEN_AT_LINE_SUPPORTED,
        )
    });
    &NAMES
}

fn advertised_method_names(
    file_viewer_supported: bool,
    offhost_supported: bool,
    open_at_line_supported: bool,
) -> Vec<&'static str> {
    supported_client_shell_method_names()
        .iter()
        .copied()
        .filter(|method| {
            file_viewer_supported
                || !(FILE_VIEWER_METHODS.contains(method)
                    || FILE_INSIGHT_METHODS.contains(method)
                    || *method == OPEN_FILE_WITH_METHOD)
        })
        .filter(|method| {
            offhost_supported
                || !(OFFHOST_FILE_VIEWER_METHODS.contains(method)
                    || OFFHOST_DETAILS_METHODS.contains(method)
                    || OFFHOST_WRITE_METHODS.contains(method)
                    || *method == OFFHOST_OPEN_FILE_WITH_METHOD)
        })
        .filter(|method| open_at_line_supported || !FILE_OPEN_AT_LINE_METHODS.contains(method))
        .collect()
}

pub(crate) fn supports_client_shell_method_name(method: &str) -> bool {
    supported_client_shell_method_names().contains(&method)
}

pub(crate) fn supports_client_shell_method(method: &Method) -> bool {
    method.operation().client_shell
}

pub(crate) fn error_response(id: String, code: &str, message: impl Into<String>) -> String {
    serde_json::to_string(&ErrorResponse {
        id,
        error: ErrorBody {
            code: code.into(),
            message: message.into(),
        },
    })
    .unwrap_or_else(|_| {
        r#"{"id":"","error":{"code":"serialization_error","message":"failed to serialize endpoint response"}}"#.into()
    })
}

pub(crate) fn success_message_with_result(
    boot_id: String,
    request_id: String,
    result: crate::api::schema::ResponseResult,
) -> crate::protocol::ServerMessage {
    let response = serde_json::to_string(&crate::api::schema::SuccessResponse {
        id: request_id.clone(),
        result,
    })
    .unwrap_or_else(|_| {
        error_response(
            request_id.clone(),
            "serialization_error",
            "failed to serialize endpoint response",
        )
    });
    crate::protocol::ServerMessage::ClientShellEndpointResponseChunk {
        boot_id,
        request_id,
        final_chunk: true,
        data: response.into_bytes(),
    }
}

pub(crate) fn error_message(
    boot_id: String,
    request_id: String,
    code: &str,
    message: impl Into<String>,
) -> crate::protocol::ServerMessage {
    let response = error_response(request_id.clone(), code, message);
    crate::protocol::ServerMessage::ClientShellEndpointResponseChunk {
        boot_id,
        request_id,
        final_chunk: true,
        data: response.into_bytes(),
    }
}

fn correlate_response_id(response: String, request_id: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&response) else {
        return response;
    };
    let Some(id) = value.get_mut("id") else {
        return response;
    };
    if id.as_str() == Some(request_id) {
        return response;
    }
    *id = serde_json::Value::String(request_id.to_owned());
    serde_json::to_string(&value).unwrap_or(response)
}

pub(crate) fn spawn_response_waiter(
    client_id: u64,
    boot_id: String,
    request_id: String,
    response_rx: mpsc::Receiver<String>,
    server_event_tx: tokio_mpsc::Sender<ServerEvent>,
) -> io::Result<()> {
    std::thread::Builder::new()
        .name("herdr-client-endpoint-response".into())
        .spawn(move || {
            let response = response_rx.recv().unwrap_or_else(|_| {
                error_response(
                    request_id.clone(),
                    "server_unavailable",
                    "endpoint command ended without a response",
                )
            });
            let response = correlate_response_id(response, &request_id).into_bytes();
            if response.is_empty() {
                let _ = server_event_tx.blocking_send(
                    ServerEvent::ClientShellEndpointResponseChunkReady {
                        client_id,
                        boot_id,
                        request_id,
                        final_chunk: true,
                        data: Vec::new(),
                    },
                );
                return;
            }
            let chunk_count = response.len().div_ceil(ENDPOINT_RESPONSE_CHUNK_BYTES);
            for (index, chunk) in response.chunks(ENDPOINT_RESPONSE_CHUNK_BYTES).enumerate() {
                if server_event_tx
                    .blocking_send(ServerEvent::ClientShellEndpointResponseChunkReady {
                        client_id,
                        boot_id: boot_id.clone(),
                        request_id: request_id.clone(),
                        final_chunk: index + 1 == chunk_count,
                        data: chunk.to_vec(),
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use sha2::{Digest, Sha256};

    use super::*;

    fn collect_schema_refs(value: &serde_json::Value, refs: &mut BTreeSet<String>) {
        match value {
            serde_json::Value::Object(object) => {
                if let Some(reference) = object.get("$ref").and_then(serde_json::Value::as_str) {
                    if let Some(name) = reference.rsplit('/').next() {
                        refs.insert(name.to_owned());
                    }
                }
                for value in object.values() {
                    collect_schema_refs(value, refs);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    collect_schema_refs(value, refs);
                }
            }
            _ => {}
        }
    }

    fn normalized_wire_schema(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(object) => serde_json::Value::Object(
                object
                    .iter()
                    .filter(|(key, _)| {
                        !matches!(
                            key.as_str(),
                            "description" | "examples" | "readOnly" | "title" | "writeOnly"
                        )
                    })
                    .map(|(key, value)| (key.clone(), normalized_wire_schema(value)))
                    .collect(),
            ),
            serde_json::Value::Array(values) => {
                serde_json::Value::Array(values.iter().map(normalized_wire_schema).collect())
            }
            _ => value.clone(),
        }
    }

    fn endpoint_method_shape_digests() -> BTreeMap<String, String> {
        let schema = serde_json::to_value(schemars::schema_for!(crate::api::schema::Request))
            .expect("request schema");
        let definitions = schema
            .get("$defs")
            .and_then(serde_json::Value::as_object)
            .expect("request definitions");
        let branches = schema
            .get("oneOf")
            .and_then(serde_json::Value::as_array)
            .expect("request method branches");
        let mut digests = BTreeMap::new();

        for method in supported_client_shell_method_names() {
            let branch = branches
                .iter()
                .find(|branch| {
                    branch
                        .pointer("/properties/method/const")
                        .and_then(serde_json::Value::as_str)
                        == Some(method)
                })
                .unwrap_or_else(|| panic!("missing request schema branch for {method}"));
            let mut referenced_names = BTreeSet::new();
            collect_schema_refs(branch, &mut referenced_names);
            let mut visited_names = BTreeSet::new();
            let mut selected_definitions = serde_json::Map::new();
            while let Some(name) = referenced_names.pop_first() {
                if !visited_names.insert(name.clone()) {
                    continue;
                }
                let definition = definitions
                    .get(&name)
                    .unwrap_or_else(|| panic!("missing schema definition {name} for {method}"));
                collect_schema_refs(definition, &mut referenced_names);
                selected_definitions.insert(name, normalized_wire_schema(definition));
            }
            let shape = serde_json::json!({
                "request": normalized_wire_schema(branch),
                "definitions": selected_definitions,
            });
            let bytes = serde_json::to_vec(&shape).expect("method shape json");
            digests.insert(method.to_string(), format!("{:x}", Sha256::digest(bytes)));
        }

        digests
    }

    #[test]
    fn advertised_client_shell_method_shapes_stay_at_the_v1_contract() {
        let expected: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-v1.json"
        )))
        .expect("endpoint method shape fixture");
        let mut actual = endpoint_method_shape_digests();
        // Freeze additive methods separately without rewriting the published fixture.
        assert_eq!(
            actual.remove("container.list").as_deref(),
            Some("07406b3788fd2d545579a4d5e10700386dc63e70e0be8f7533049058f46aca13")
        );
        assert_eq!(
            actual.remove("container.open").as_deref(),
            Some("b4a5504d496cf3424457ddb2a4c450f957e0e9bda7b936fb533a9cd4611e489e")
        );
        assert_eq!(
            actual.remove("ssh.container.list").as_deref(),
            Some("1af025446eb26d177b9df17a1088029e2e713a43b3f4f888a44d000763b50519")
        );
        assert_eq!(
            actual.remove("ssh.container.open").as_deref(),
            Some("4a4ac21adfcbc34698f0cedd0b4b1646eae0ea60600bb01fd6a7f899f57c668e")
        );
        assert_eq!(
            actual.remove("pane.clear").as_deref(),
            Some("0301d288ba198ddaa427dd7421c71911cccaf4ea03544531efa8b67ca21b08f6")
        );
        assert_eq!(
            actual.remove("pane.link.resolve").as_deref(),
            Some("f5e4a3e01453ae7b188f127ce951c12c20e0bebcc17cc364eeb6d1a01fd5bf81")
        );
        assert_eq!(
            actual.remove("ssh.hosts").as_deref(),
            Some("ccee86d255da6f3914dac9269f3718e5a6825108cb8358ec25659e82b13a5721")
        );
        assert_eq!(
            actual.remove("ssh.open").as_deref(),
            Some("248ed6ee395f6691f6ae8027ccd97a39c7fa935937de8931930133ab42800eac")
        );
        assert_eq!(
            actual.remove("tab.create_inherit").as_deref(),
            Some("2615865e0cb00ce106c05659ca51d20732523a4b5993eec353ea1e05078e4f01")
        );
        assert_eq!(
            actual.remove("pane.split_inherit").as_deref(),
            Some("c6e80d06334735f7d7fcfcb21bff1228b9b23c856a71ca6e3c40eedb8c09c374")
        );
        let workbench: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-files-workbench.json"
        )))
        .expect("files workbench endpoint method shape fixture");
        let mut workbench_actual = BTreeMap::new();
        for method in FILE_INSIGHT_METHODS.iter().chain(&OFFHOST_WRITE_METHODS) {
            workbench_actual.insert(
                (*method).to_owned(),
                actual.remove(*method).expect("files workbench method"),
            );
        }
        assert_eq!(workbench_actual, workbench, "files workbench method shapes");
        let details: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-files-details.json"
        )))
        .expect("files details endpoint method shape fixture");
        let mut details_actual = BTreeMap::new();
        for method in FILE_OPEN_AT_LINE_METHODS
            .iter()
            .chain(&OFFHOST_DETAILS_METHODS)
            .chain(&["files.stat"])
        {
            details_actual.insert(
                (*method).to_owned(),
                actual.remove(*method).expect("files details method"),
            );
        }
        assert_eq!(details_actual, details, "files details method shapes");
        let open_with: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-open-with.json"
        )))
        .expect("open with endpoint method shape fixture");
        let mut open_with_actual = BTreeMap::new();
        for method in [OFFHOST_OPEN_FILE_WITH_METHOD, OPEN_FILE_WITH_METHOD] {
            open_with_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("open with method"),
            );
        }
        assert_eq!(open_with_actual, open_with, "open with method shapes");

        let file_viewer: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-file-viewer.json"
        )))
        .expect("file viewer endpoint method shape fixture");
        for (method, digest) in &file_viewer {
            assert_eq!(
                actual.remove(method).as_ref(),
                Some(digest),
                "file viewer endpoint method {method} changed shape"
            );
        }

        let offhost: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-offhost.json"
        )))
        .expect("off-host endpoint method shape fixture");
        let mut offhost_actual = BTreeMap::new();
        for method in OFFHOST_FILE_VIEWER_METHODS {
            offhost_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("off-host method"),
            );
        }
        assert_eq!(offhost_actual, offhost, "off-host method shapes");

        let upload: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-upload.json"
        )))
        .expect("upload endpoint method shape fixture");
        let mut upload_actual = BTreeMap::new();
        for method in [
            "pane.upload.begin",
            "pane.upload.cancel",
            "pane.upload.finish",
            "pane.upload.write",
        ] {
            upload_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("upload method"),
            );
        }
        assert_eq!(upload_actual, upload, "upload method shapes");

        let download: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-download.json"
        )))
        .expect("download endpoint method shape fixture");
        let mut download_actual = BTreeMap::new();
        for method in [
            "pane.download.begin",
            "pane.download.cancel",
            "pane.download.read",
        ] {
            download_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("download method"),
            );
        }
        assert_eq!(download_actual, download, "download method shapes");

        let preview: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-preview.json"
        )))
        .expect("preview endpoint method shape fixture");
        let mut preview_actual = BTreeMap::new();
        for method in ["preview.list", "preview.start", "preview.stop"] {
            preview_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("preview method"),
            );
        }
        assert_eq!(preview_actual, preview, "preview method shapes");

        let assist: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-assist.json"
        )))
        .expect("assist endpoint method shape fixture");
        let mut assist_actual = BTreeMap::new();
        for method in [
            "assist.list",
            "assist.products",
            "assist.refresh",
            "assist.start",
        ] {
            assist_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("assist method"),
            );
        }
        assert_eq!(assist_actual, assist, "assist method shapes");

        let assumptions: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-assumptions.json"
        )))
        .expect("assumptions endpoint method shape fixture");
        let mut assumptions_actual = BTreeMap::new();
        for method in [
            "agent.assumptions.ask",
            "agent.assumptions.get",
            "agent.assumptions.list",
            "agent.assumptions.reply",
        ] {
            assumptions_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("assumptions method"),
            );
        }
        assert_eq!(assumptions_actual, assumptions, "assumptions method shapes");

        let agent_sessions: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-agent-sessions.json"
        )))
        .expect("agent sessions endpoint method shape fixture");
        let mut agent_sessions_actual = BTreeMap::new();
        for method in [
            "agent.sessions.list",
            "agent.sessions.mark",
            "agent.sessions.open",
        ] {
            agent_sessions_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("agent sessions method"),
            );
        }
        assert_eq!(
            agent_sessions_actual, agent_sessions,
            "agent sessions method shapes"
        );

        let verify: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-verify.json"
        )))
        .expect("verify endpoint method shape fixture");
        let mut verify_actual = BTreeMap::new();
        for method in [
            "verify.allow",
            "verify.cancel",
            "verify.get",
            "verify.list",
            "verify.run",
            "verify.send_back",
            "verify.standings",
            "verify.status",
        ] {
            verify_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("verify method"),
            );
        }
        assert_eq!(verify_actual, verify, "verify method shapes");

        let command_marks: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-command-marks.json"
        )))
        .expect("command mark endpoint method shape fixture");
        let mut command_marks_actual = BTreeMap::new();
        for method in ["pane.command_output_range", "pane.prompt_motion"] {
            command_marks_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("command mark method"),
            );
        }
        assert_eq!(
            command_marks_actual, command_marks,
            "command mark method shapes"
        );

        let recording: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-recording.json"
        )))
        .expect("recording endpoint method shape fixture");
        let mut recording_actual = BTreeMap::new();
        for method in ["recording.start", "recording.stop"] {
            recording_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("recording method"),
            );
        }
        assert_eq!(recording_actual, recording, "recording method shapes");

        let plugin_views: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-method-shapes-plugin-views.json"
        )))
        .expect("plugin view endpoint method shape fixture");
        let mut plugin_views_actual = BTreeMap::new();
        for method in [
            "plugin.layout.list",
            "plugin.layout.read",
            "plugin.view.read",
            "plugin.view.select",
        ] {
            plugin_views_actual.insert(
                method.to_owned(),
                actual.remove(method).expect("plugin view method"),
            );
        }
        assert_eq!(
            plugin_views_actual, plugin_views,
            "plugin view method shapes"
        );

        let mut added = BTreeMap::new();
        for method in [
            "file.read",
            "files.cancel",
            "files.search",
            "files.plan",
            "files.replace",
            "files.operate",
            "pane.get",
        ] {
            added.insert(
                method.to_owned(),
                actual.remove(method).expect("new filesystem method"),
            );
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/endpoint-method-shapes-investigation.json");
        let added_expected: BTreeMap<String, String> = serde_json::from_str(
            &std::fs::read_to_string(path).expect("investigation method fixture"),
        )
        .expect("new method shapes");
        assert_eq!(added, added_expected, "new filesystem method shapes");
        // The Go to picker's reads, advertised to the client shell later.
        assert_eq!(
            actual.remove("pane.read").as_deref(),
            Some("85dbb95417f7b04684f24c8fa9dbfa5c7a218c9829bcace71dce17ec03044960")
        );
        assert_eq!(
            actual.remove("task.list").as_deref(),
            Some("b2c0415f3f23c5ae9bf3cd0d9313a64be0e0e564f78722eb633b2ef886fc7082")
        );
        assert_eq!(
            actual.remove("task.result").as_deref(),
            Some("1392d5dc85f4b17ccde2529b9e090cba03170ade1bee779a0b5dfcb24e23eb69")
        );
        assert_eq!(
            actual, expected,
            "an existing endpoint method changed shape; add load-bearing behavior as a new advertised method or explicitly gate new fields"
        );
    }

    #[test]
    fn advertised_client_shell_methods_are_sorted_unique_and_in_schema() {
        assert!(supported_client_shell_method_names()
            .windows(2)
            .all(|pair| pair[0] < pair[1]));

        fn collect_method_constants(value: &serde_json::Value, methods: &mut Vec<String>) {
            match value {
                serde_json::Value::Object(object) => {
                    if let Some(method) = object
                        .get("const")
                        .and_then(serde_json::Value::as_str)
                        .filter(|value| value.contains('.'))
                    {
                        methods.push(method.to_owned());
                    }
                    for value in object.values() {
                        collect_method_constants(value, methods);
                    }
                }
                serde_json::Value::Array(values) => {
                    for value in values {
                        collect_method_constants(value, methods);
                    }
                }
                _ => {}
            }
        }

        let schema = serde_json::to_value(schemars::schema_for!(crate::api::schema::Request))
            .expect("request schema");
        let mut schema_methods = Vec::new();
        collect_method_constants(&schema, &mut schema_methods);
        for method in supported_client_shell_method_names() {
            assert!(
                schema_methods.iter().any(|candidate| candidate == method),
                "advertised endpoint method {method:?} is absent from the request schema"
            );
        }
    }

    #[test]
    fn hosts_without_the_file_viewer_leave_its_methods_unadvertised() {
        let supported = supported_client_shell_method_names();

        let without: Vec<&str> = advertised_method_names(false, true, true);

        assert_eq!(advertised_method_names(true, true, true), supported);
        let dropped: Vec<&str> = supported
            .iter()
            .copied()
            .filter(|method| !without.contains(method))
            .collect();
        assert_eq!(
            dropped,
            [
                "directory.index",
                "directory.list",
                "file.diff",
                "file.read",
                "file.read_bytes",
                "files.cancel",
                "files.git_status",
                "files.operate",
                "files.plan",
                "files.replace",
                "files.search",
                "files.stat",
                "pane.open_editor",
                "pane.open_file_with"
            ]
        );
    }

    #[test]
    fn hosts_without_off_host_panes_leave_the_pane_directory_methods_unadvertised() {
        let supported = supported_client_shell_method_names();

        let without = advertised_method_names(true, false, true);

        let dropped: Vec<&str> = supported
            .iter()
            .copied()
            .filter(|method| !without.contains(method))
            .collect();
        assert_eq!(
            dropped,
            [
                "pane.directory.index",
                "pane.directory.list",
                "pane.directory.open_editor",
                "pane.directory.open_file",
                "pane.directory.open_file_with",
                "pane.file.read",
                "pane.file.stat",
                "pane.file.write"
            ]
        );
        assert_eq!(
            crate::platform::OFFHOST_FILE_VIEWER_SUPPORTED,
            cfg!(unix),
            "only Unix servers can run ssh and container panes"
        );
    }

    #[test]
    fn hosts_that_cannot_open_at_a_line_leave_pane_open_file_unadvertised() {
        let supported = supported_client_shell_method_names();

        let without = advertised_method_names(true, true, false);

        let dropped: Vec<&str> = supported
            .iter()
            .copied()
            .filter(|method| !without.contains(method))
            .collect();
        assert_eq!(dropped, ["pane.open_file"]);
        assert_eq!(crate::platform::FILE_OPEN_AT_LINE_SUPPORTED, cfg!(unix));
    }

    #[test]
    fn client_shell_lane_excludes_api_front_door_and_lifecycle_methods() {
        assert!(supports_client_shell_method(
            &Method::ClientShellSurfaceSet(crate::api::schema::ClientShellSurfaceSetParams {
                active: false,
            })
        ));
        assert!(supports_client_shell_method(&Method::ServerReloadConfig(
            crate::api::schema::EmptyParams::default(),
        )));
        assert!(supports_client_shell_method(&Method::PaneLinkActivate(
            crate::api::schema::PaneLinkActivateParams {
                pane_id: "w1:p1".into(),
                viewport_row: 0,
                col: 0,
                content_revision: None,
                offset_from_bottom: None,
            },
        )));
        assert!(supports_client_shell_method(&Method::PaneLinkResolve(
            crate::api::schema::PaneLinkActivateParams {
                pane_id: "w1:p1".into(),
                viewport_row: 0,
                col: 0,
                content_revision: None,
                offset_from_bottom: None,
            },
        )));
        assert!(!supports_client_shell_method(&Method::Ping(
            crate::api::schema::PingParams::default(),
        )));
        assert!(!supports_client_shell_method(&Method::ServerStop(
            crate::api::schema::EmptyParams::default(),
        )));
    }

    #[test]
    fn endpoint_response_uses_the_client_request_id() {
        let response = serde_json::json!({
            "id": "endpoint:boot-a:7:client-shell:1",
            "result": { "type": "ok" }
        })
        .to_string();

        let correlated = correlate_response_id(response, "client-shell:1");
        let decoded: serde_json::Value = serde_json::from_str(&correlated).expect("response json");

        assert_eq!(decoded["id"], "client-shell:1");
    }

    #[test]
    fn endpoint_responses_are_chunked_without_truncation() {
        let (response_tx, response_rx) = mpsc::channel();
        let (event_tx, mut event_rx) = tokio_mpsc::channel(8);
        spawn_response_waiter(
            7,
            "boot-a".into(),
            "request-a".into(),
            response_rx,
            event_tx,
        )
        .unwrap();
        let response = "x".repeat(ENDPOINT_RESPONSE_CHUNK_BYTES + 17);
        response_tx.send(response.clone()).unwrap();

        let mut received = Vec::new();
        loop {
            let ServerEvent::ClientShellEndpointResponseChunkReady {
                client_id,
                boot_id,
                request_id,
                final_chunk,
                data,
            } = event_rx.blocking_recv().expect("response chunk")
            else {
                panic!("expected response chunk");
            };
            assert_eq!(client_id, 7);
            assert_eq!(boot_id, "boot-a");
            assert_eq!(request_id, "request-a");
            received.extend(data);
            if final_chunk {
                break;
            }
        }

        assert_eq!(received, response.as_bytes());
    }
}
