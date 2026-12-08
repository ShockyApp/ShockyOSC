//! Import and export of triggers and feedback.
use super::App;
use crate::config;
use crate::rules::Rules;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// An open file dialog, and what to save there. None = importing.
pub type Picking = (Receiver<Option<PathBuf>>, Option<Rules>);

impl App {
    /// On its own thread, so Stop keeps working while the dialog is open.
    pub(super) fn pick(&mut self, export: Option<Rules>) {
        if self.picking.is_some() {
            return; // one dialog at a time
        }
        let (tx, rx) = channel();
        let dialog = rfd::FileDialog::new().add_filter("Triggers", &["toml"]);
        let saving = export.is_some();
        std::thread::spawn(move || {
            let picked = if saving { dialog.set_file_name("triggers.toml").save_file() } else { dialog.pick_file() };
            let _ = tx.send(picked);
        });
        self.picking = Some((rx, export));
    }

    pub(super) fn file_picked(&mut self) {
        let picked = match self.picking.as_ref().map(|(rx, _)| rx.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(picked) => picked.ok().flatten(),
        };
        let export = self.picking.take().and_then(|(_, export)| export);
        let Some(path) = picked else { return };
        if let Some(rules) = export {
            self.error = config::write(&path, &rules).err();
            return;
        }
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| Rules::parse(&t)) {
            Ok(theirs) => self.rules.add(theirs, false), // off until they've been looked over
            Err(e) => self.error = Some(format!("That file can't be imported. {e}")),
        }
    }
}
