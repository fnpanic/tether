//! File transfer wrappers (the `FileManager` trait lives in the crate-private client module).

use serde_json::{json, Value};

use super::TauriSession;
use crate::client::file_trait::FileManager;

pub fn home_dir() -> String {
    base::fs::get_home_as_string()
}

pub fn read_local_dir(path: &str, hidden: bool) -> Result<Value, String> {
    let fd = base::fs::read_dir(&base::fs::get_path(path), hidden).map_err(|e| e.to_string())?;
    let entries: Vec<Value> = fd
        .entries
        .iter()
        .map(|e| {
            json!({
                "name": e.name, "type": e.entry_type.value(), "is_hidden": e.is_hidden,
                "size": e.size, "modified": e.modified_time,
            })
        })
        .collect();
    Ok(json!({ "path": fd.path, "entries": entries }))
}

pub fn read_remote_dir(s: &TauriSession, path: String, hidden: bool) {
    s.read_remote_dir(path, hidden);
}

/// `resume`: a job the lost connection cut off. A file that arrived in part goes on where it
/// stopped; for one that is there whole the window is asked, as at the first try.
pub fn send_files(
    s: &TauriSession,
    id: i32,
    path: String,
    to: String,
    hidden: bool,
    is_remote: bool,
    resume: bool,
) {
    if resume {
        s.add_job(id, 0, path, to, 0, hidden, is_remote);
        s.resume_job(id, is_remote);
    } else {
        s.send_files(id, 0, path, to, 0, hidden, is_remote);
    }
}

pub fn cancel_job(s: &TauriSession, id: i32) {
    s.cancel_job(id);
}

pub fn create_dir(s: &TauriSession, id: i32, path: String, is_remote: bool) {
    s.create_dir(id, path, is_remote);
}

/// `file_num` comes back with the answer for a file.
pub fn remove(s: &TauriSession, id: i32, path: String, file_num: i32, is_remote: bool, is_dir: bool) {
    if is_dir {
        s.remove_dir_all(id, path, is_remote, true);
    } else {
        s.remove_file(id, path, file_num, is_remote);
    }
}

/// Removes the folder `path` and the empty folders below it (after its files were removed).
pub fn remove_empty_dirs(s: &TauriSession, id: i32, path: String, is_remote: bool) {
    s.remove_dir(id, path, is_remote);
}

pub fn confirm_override(
    s: &TauriSession,
    id: i32,
    file_num: i32,
    need_override: bool,
    remember: bool,
    is_upload: bool,
) {
    s.set_confirm_override_file(id, file_num, need_override, remember, is_upload);
}
