use std::{fs, os::unix::fs::PermissionsExt, path::Path};

pub fn bundle(dir: &Path, id: &str, writable: bool) {
    fs::create_dir(dir).unwrap();
    let manifest = serde_json::json!({
        "protocol_version":1, "provider_id":id, "display_name":"Store & Archive",
        "vendor":"Fixture", "plugin_version":"1", "executable":"run",
        "auth":{"kind":"fields", "fields":[
            {"id":"endpoint","label":"HTTPS endpoint","required":true,"placeholder":"https://example.invalid"},
            {"id":"region","label":"Region","required":true,"default_value":"eu"},
            {"id":"key","label":"Key & password","required":true,"secret":true,"default_value":"ignored"},
            {"id":"prefix","label":"Prefix"}
        ]},
        "capabilities":{"feed_mode":"full_snapshot","write_create":writable}
    });
    fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    // The host mounts the bundle at /plugin when Bubblewrap is available.
    let binary = dir.join("fixture");
    let exe = std::env::current_exe().unwrap();
    if fs::hard_link(&exe, &binary).is_err() {
        fs::copy(exe, &binary).unwrap();
    }
    let run = dir.join("run");
    fs::write(&run, format!(
        "#!/bin/sh\nif [ -x /plugin/fixture ]; then exec /plugin/fixture --plugin-fixture; fi\nexec '{}' --plugin-fixture\n",
        binary.to_string_lossy().replace('\'', "'\\''")
    )).unwrap();
    fs::set_permissions(run, fs::Permissions::from_mode(0o700)).unwrap();
}
