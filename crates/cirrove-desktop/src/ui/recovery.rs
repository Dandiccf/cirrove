//! Local-only recovery. The daemon owns generation selection and integrity checks.
use super::*;
use crate::recovery::{
    Selection,
    active::{self, Cursor, Page},
};
use cirrove_service::{jobs::Job, recent::LocalChange};

/// A destination can contain long unbroken names. Keep the progress
/// indicator and actions outside the scrolling message.
pub(super) fn export_message(content: &gtk::Box, initial: &str) -> gtk::Label {
    let message = gtk::Label::builder()
        .label(initial)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .build();
    // A soft hyphen would look like part of the destination filename.
    let attributes = gtk::pango::AttrList::new();
    attributes.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
    message.set_attributes(Some(&attributes));
    let scroll = gtk::ScrolledWindow::builder()
        .overlay_scrolling(false)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .max_content_width(412) // 460 minus the two content margins
        .propagate_natural_height(true)
        .max_content_height(300)
        .child(&message)
        .build();
    content.append(&scroll);
    message
}

pub(super) fn finish_export(dialog: &adw::Dialog, content: &gtk::Box, success: bool) {
    dialog.set_title(&if success {
        gettext("Local copy saved")
    } else {
        gettext("Export not confirmed")
    });
    let close = gtk::Button::with_label(&gettext("Close"));
    let weak_dialog = dialog.downgrade();
    close.connect_clicked(move |_| {
        if let Some(dialog) = weak_dialog.upgrade() {
            dialog.close();
        }
    });
    content.append(&close);
    dialog.set_follows_content_size(true);
}

fn sync_dropdown_height(dropdown: &gtk::DropDown) {
    if !dropdown.is_mapped() {
        return;
    }
    let previous = dropdown.height_request();
    dropdown.set_height_request(-1);
    let width = dropdown.width();
    let for_width = if width > 0 { width } else { -1 };
    let (_, natural, _, _) = dropdown.measure(gtk::Orientation::Vertical, for_width);
    dropdown.set_height_request(natural);
    if natural != previous {
        dropdown.queue_resize();
    }
}

fn schedule_dropdown_height_sync(dropdown: &gtk::DropDown) {
    sync_dropdown_height(dropdown);
    let remaining = Cell::new(6u8);
    let last_width = Cell::new(dropdown.width());
    dropdown.add_tick_callback(move |drop, _| {
        if !drop.is_mapped() {
            return glib::ControlFlow::Break;
        }
        let width = drop.width();
        sync_dropdown_height(drop);
        if width != last_width.get() {
            last_width.set(width);
            remaining.set(3);
            return glib::ControlFlow::Continue;
        }
        let left = remaining.get().saturating_sub(1);
        remaining.set(left);
        if left == 0 && width > 0 {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// Keep the version and size visible even when the file name is a
/// single long word. Use the same layout for the button and popup.
pub(super) fn version_picker(selections: &[Selection]) -> (gtk::Box, gtk::DropDown) {
    let model = gtk::StringList::new(&[]);
    let mut captions = Vec::with_capacity(selections.len());
    for selection in selections {
        let (template, version) = match selection {
            Selection::Saved(save) => (gettext("{} — saved version {}, {} bytes"), save.sequence),
            Selection::Working(file) => (
                gettext("{} — working version {}, {} bytes"),
                file.generation,
            ),
        };
        let caption = |name: &str| {
            fill(
                &template,
                &[name, &version.to_string(), &selection.size().to_string()],
            )
        };
        let name = selection.name();
        model.append(&caption(name));
        // Pango shortens only the last wrapped line, which can hide the
        // extension. Shorten the filename before inserting it into the
        // translation. Preserve the full model string for assistive tools.
        let compact = if name.chars().count() > 100 {
            let start: String = name.chars().take(40).collect();
            let end = name.char_indices().rev().nth(39).expect("long filename").0;
            Some(caption(&format!("{start}…{}", &name[end..])))
        } else {
            None
        };
        captions.push(compact);
    }
    let choice = gtk::DropDown::new(Some(model), None::<gtk::Expression>);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let item = object
            .downcast_ref::<gtk::ListItem>()
            .expect("dropdown item");
        let label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .width_chars(35)
            .max_width_chars(35)
            .lines(4)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        let attributes = gtk::pango::AttrList::new();
        attributes.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
        label.set_attributes(Some(&attributes));
        item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, object| {
        let item = object
            .downcast_ref::<gtk::ListItem>()
            .expect("dropdown item");
        let label = item
            .child()
            .and_downcast::<gtk::Label>()
            .expect("version label");
        let text = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .expect("version text");
        let full = text.string();
        let short = captions
            .get(item.position() as usize)
            .and_then(Option::as_deref);
        label.set_text(short.unwrap_or(&full));
        label.set_tooltip_text(Some(&full));
        label.update_property(&[gtk::accessible::Property::Label(&full)]);
    });
    choice.set_factory(Some(&factory));
    let picker = gtk::Box::new(gtk::Orientation::Vertical, 2);
    picker.append(&choice);
    // Keep diagnostics outside the potentially shortened filename. Use the
    // same selection index as export, including for older failed-only rows.
    let reasons: Vec<_> = selections
        .iter()
        .map(|selection| match selection {
            Selection::Saved(save) if save.state == "failed" => Some(
                crate::model::failure_labels(save.replacement_failure, save.creation_failure)
                    .recovery,
            ),
            _ => None,
        })
        .collect();
    if reasons.iter().any(Option::is_some) {
        let detail = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(35)
            .build();
        detail.add_css_class("caption");
        let attributes = gtk::pango::AttrList::new();
        attributes.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
        detail.set_attributes(Some(&attributes));
        picker.append(&detail);
        let update = move |dropdown: &gtk::DropDown| {
            let reason = reasons.get(dropdown.selected() as usize).copied().flatten();
            detail.set_text(&reason.map(gettext).unwrap_or_default());
            detail.set_visible(reason.is_some());
        };
        update(&choice);
        choice.connect_selected_notify(update);
    }
    // Measure only once mapped under the window's font scale and allocated width,
    // so short scrolling viewports never squeeze the multi-line caption below its
    // true scaled height.
    choice.connect_map(|dropdown| {
        schedule_dropdown_height_sync(dropdown);
        let last_width = Cell::new(dropdown.width());
        let weak = dropdown.downgrade();
        glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
            let Some(drop) = weak.upgrade().filter(|d| d.is_mapped()) else {
                return glib::ControlFlow::Break;
            };
            let width = drop.width();
            if width != last_width.get() {
                last_width.set(width);
                sync_dropdown_height(&drop);
            }
            glib::ControlFlow::Continue
        });
    });
    choice.connect_selected_notify(schedule_dropdown_height_sync);
    (picker, choice)
}

impl Window {
    pub fn choose_recovery_save(self: &Rc<Self>, id: &str) {
        if self.card(id).is_some_and(|c| !c.enabled && !c.mounted) {
            self.load_offline_recovery(id, crate::recovery::offline::Cursor::default());
            return;
        }
        self.load_active_recovery(id, Cursor::default());
    }
    fn load_active_recovery(self: &Rc<Self>, id: &str, cursor: Cursor) {
        let Some(card) = self
            .card(id)
            .filter(|c| c.enabled && c.mounted && c.local_recovery)
        else {
            return;
        };
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(id, n("Loading saved versions…")) {
            return;
        }
        let socket = socket.clone();
        let label = card.label.clone();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let _ = send.send(active::load(&socket, &label, cursor).await);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            if let Some(view) = ui.current() {
                ui.render(view);
            }
            if !ui.card(&card.id).is_some_and(|c| {
                c.enabled && c.mounted && c.local_recovery && c.label == card.label
            }) {
                return;
            }
            match result {
                Ok(Ok(page)) => ui.recovery_picker(card, page),
                _ => ui.notify(&gettext(
                    "Could not load local versions. The service may be unavailable.",
                )),
            }
        });
    }

    fn recovery_picker(self: &Rc<Self>, card: AccountCard, page: Page) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some(&gettext("Recover local changes")),
            Some(&gettext(
                "Up to 200 recent and 200 refused saves. Working files may be incomplete.",
            )),
        );
        let (picker, choice) = version_picker(&page.selections);
        let extra = gtk::Box::new(gtk::Orientation::Vertical, 2);
        if page.working_unavailable {
            let notice = gtk::Label::new(Some(&gettext(
                "Working files could not be loaded. This service may need updating; available saved versions are shown.",
            )));
            notice.set_wrap(true);
            extra.append(&notice);
        }
        if page.selections.is_empty() {
            extra.append(&gtk::Label::new(Some(&gettext(
                "No recoverable versions on this page.",
            ))));
        } else {
            extra.append(&picker);
        }
        dialog.set_extra_child(Some(&extra));
        dialog.add_response("cancel", &gettext("Cancel"));
        if page.next.is_some() {
            dialog.add_response("next", &gettext("Next page"));
        }
        dialog.add_response("save", &gettext("Save a local copy…"));
        dialog.set_response_enabled("save", !page.selections.is_empty());
        dialog.set_default_response(Some(if page.selections.is_empty() {
            "cancel"
        } else {
            "save"
        }));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            if response == "next" {
                if let Some(cursor) = page.next.clone() {
                    ui.load_active_recovery(&card.id, cursor);
                }
                return;
            }
            if response != "save" {
                return;
            }
            let Some(save) = page.selections.get(choice.selected() as usize) else {
                return;
            };
            ui.recovery_destination(card.clone(), save.clone());
        });
        super::guard_alert_dialog(&dialog, &window, None);
        dialog.present(Some(&window));
    }

    fn recovery_destination(self: &Rc<Self>, card: AccountCard, save: Selection) {
        let chooser = gtk::FileDialog::builder()
            .title(gettext("Save a local copy outside your cloud drives"))
            .initial_name("Recovered copy")
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        chooser.save(
            self.window.upgrade().as_ref(),
            gio::Cancellable::NONE,
            move |result| {
                let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                    return;
                };
                let Ok(file) = result else { return };
                let Some(path) = file.path() else {
                    ui.notify(&gettext("Choose a local folder outside your cloud drives."));
                    return;
                };
                ui.export_active_version(&card.id, save, path);
            },
        );
    }

    /// Start the selected local version after the destination chooser.
    pub fn export_saved_version(
        self: &Rc<Self>,
        id: &str,
        save: LocalChange,
        destination: PathBuf,
    ) {
        self.export_active_version(id, Selection::Saved(save), destination);
    }
    /// Copy the selected local version, without sealing or changing cloud intent.
    pub fn export_active_version(
        self: &Rc<Self>,
        id: &str,
        selection: Selection,
        destination: PathBuf,
    ) {
        let Some(current) = self
            .card(id)
            .filter(|c| c.enabled && c.mounted && c.local_recovery)
        else {
            return;
        };
        if matches!(&selection, Selection::Saved(save) if !crate::recovery::eligible(save)) {
            return;
        }
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::Dialog::builder()
            .title(gettext("Saving a local copy"))
            .content_width(460)
            .can_close(false)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        let message = export_message(
            &content,
            &gettext(
                "The selected local version stays in Cirrove. Existing destination files will not be replaced.",
            ),
        );
        let progress = gtk::ProgressBar::new();
        let stop = gtk::Button::with_label(&gettext("Stop"));
        stop.set_sensitive(false);
        content.append(&progress);
        content.append(&stop);
        toolbar.set_content(Some(&content));
        dialog.set_child(Some(&toolbar));
        dialog.present(Some(&window));
        let job_id = Rc::new(RefCell::new(None::<String>));
        let socket_stop = socket.clone();
        let runtime_stop = runtime.clone();
        let label_stop = current.label.clone();
        let stop_id = job_id.clone();
        stop.connect_clicked(move |button| {
            let Some(id) = stop_id.borrow().clone() else {
                return;
            };
            button.set_sensitive(false);
            let socket = socket_stop.clone();
            let label = label_stop.clone();
            runtime_stop.spawn(async move {
                let _ = cirrove_service::stop_job(
                    &socket,
                    &cirrove_service::StopJobRequest { label, id },
                )
                .await;
            });
        });
        let socket = socket.clone();
        let label = current.label;
        let source = selection.clone();
        let target = destination.clone();
        let account_id = current.id;
        let (send, mut receive) = tokio::sync::mpsc::channel::<Result<Job, ()>>(2);
        runtime.spawn(async move {
            let first = match active::start(&socket, &label, &source, &target).await {
                Ok(reply) if reply.refusal.is_none() => reply.job,
                _ => None,
            };
            let Some(mut job) = first else {
                let _ = send.send(Err(())).await;
                return;
            };
            let id = job.id.clone();
            loop {
                let running = job.running();
                if send.send(Ok(job)).await.is_err() || !running {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                job = match cirrove_service::status(&socket).await {
                    Ok(status) => match status
                        .accounts
                        .into_iter()
                        .find(|a| a.account_id == account_id)
                        .and_then(|a| a.jobs.into_iter().find(|j| j.id == id))
                    {
                        Some(job) => job,
                        None => {
                            let _ = send.send(Err(())).await;
                            break;
                        }
                    },
                    Err(_) => {
                        let _ = send.send(Err(())).await;
                        break;
                    }
                };
            }
        });
        glib::spawn_future_local(async move {
            let mut success = false;
            let mut initial = None;
            while let Some(update) = receive.recv().await {
                let Ok(job) = update else { break };
                initial.get_or_insert_with(|| job.clone());
                *job_id.borrow_mut() = Some(job.id.clone());
                progress.set_fraction(if job.bytes_total == 0 {
                    0.0
                } else {
                    (job.bytes_done as f64 / job.bytes_total as f64).clamp(0.0, 1.0)
                });
                message.set_text(&fill(
                    &gettext("{} of {} bytes copied"),
                    &[&job.bytes_done.to_string(), &job.bytes_total.to_string()],
                ));
                stop.set_sensitive(job.state == cirrove_service::jobs::JobState::Running);
                if !job.running() {
                    success = initial.as_ref().is_some_and(|first| {
                        crate::recovery::confirmed_selection(first, &job, &selection, &destination)
                    });
                    break;
                }
            }
            stop.set_visible(false);
            dialog.set_can_close(true);
            if success {
                progress.set_fraction(1.0);
                let text = match selection {
                    Selection::Saved(_) => {
                        gettext("Verified copy saved to {}. The cloud operation is unchanged.")
                    }
                    Selection::Working(_) => gettext(
                        "Working copy saved to {}. It contains the selected working version, which may include an unfinished edit. This export did not upload or discard changes.",
                    ),
                };
                message.set_text(&fill(&text, &[&destination.to_string_lossy()]));
            } else {
                message.set_text(&gettext("Export was not confirmed. Inspect the destination before trying again. Local changes were not discarded. If the working file changed, select its new version and try again."));
            }
            finish_export(&dialog, &content, success);
        });
    }
}
