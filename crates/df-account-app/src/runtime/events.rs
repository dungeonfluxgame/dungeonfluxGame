use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, Event, EventTarget, MouseEvent};

use crate::{
    api::ApiCall,
    patch,
    route::Route,
    state::{Effect, FocusTarget, Msg},
};

use super::{
    App,
    browser::{
        LANGUAGE_KEY, Listener, copy_text, download_text, location_key, read_location, refused,
    },
    network::Purpose,
    storage::{
        StorageRefused, bind_checkout, forget_checkout, forget_other_accounts, forget_table_action,
        keep_launcher_key, kept_launcher_key, recall_checkout, recall_table_action,
        remember_checkout, remember_table_action,
    },
};

impl App {
    pub(super) fn install_listeners(&self) -> Result<(), JsValue> {
        let mount: &EventTarget = self.dom.mount().as_ref();
        let window: &EventTarget = self.window.as_ref();
        let listeners = vec![
            self.listen(mount, "click", |app, event| app.on_click(&event))?,
            self.listen(mount, "submit", |app, event| app.on_submit(&event))?,
            self.listen(mount, "input", |app, event| app.on_field(&event))?,
            self.listen(mount, "change", |app, event| app.on_field(&event))?,
            self.listen(window, "popstate", |app, _| app.on_popstate())?,
        ];
        *self.listeners.borrow_mut() = listeners;
        Ok(())
    }

    fn listen(
        &self,
        target: &EventTarget,
        kind: &'static str,
        handler: fn(&App, Event),
    ) -> Result<Listener, JsValue> {
        let this = self.this.clone();
        Listener::add(target, kind, move |event| {
            if let Some(app) = this.upgrade() {
                // A callback starts here, so nothing retired by an earlier one is still running.
                app.drop_retired();
                handler(&app, event);
            }
        })
    }

    fn target_path(&self, event: &Event) -> Option<patch::Path> {
        let target = event.target()?.dyn_into::<web_sys::Node>().ok()?;
        self.dom.path_of(&target)
    }

    fn on_click(&self, event: &Event) {
        if self.is_dispatching.get() {
            return;
        }
        let Some(mouse) = event.dyn_ref::<MouseEvent>() else {
            return;
        };
        let Some(path) = self.target_path(event) else {
            return;
        };
        let hit = {
            let state = self.state.borrow();
            state.tree.as_ref().and_then(|tree| {
                patch::click_target(tree, &path).map(|hit| {
                    let is_link = hit.element.tag == "a";
                    let opens_new_tab =
                        is_link && hit.element.attribute("target") == Some("_blank");
                    (hit.value, is_link, opens_new_tab)
                })
            })
        };
        let Some((intent, is_link, opens_new_tab)) = hit else {
            return;
        };
        // A link that opens a new tab is always the browser's to follow; the page only hears that
        // it was used (the dashboard takes a fresh Play now key for its next press).
        if is_link && !opens_new_tab {
            // A modified click means "open in a new tab or window": the browser's job.
            if !is_plain_left_click(mouse) {
                return;
            }
            event.prevent_default();
        }
        self.dispatch(Msg::Intent(intent));
    }

    fn on_submit(&self, event: &Event) {
        if event
            .target()
            .and_then(|target| target.dyn_into::<Element>().ok())
            .is_some_and(|element| {
                element.get_attribute("data-df-oauth").as_deref() == Some("google")
            })
        {
            return;
        }
        // Always ours: a page reload would lose the form.
        event.prevent_default();
        if self.is_dispatching.get() {
            return;
        }
        let Some(path) = self.target_path(event) else {
            return;
        };
        let intent = {
            let state = self.state.borrow();
            state
                .tree
                .as_ref()
                .and_then(|tree| patch::submit_target(tree, &path).map(|hit| hit.value))
        };
        if let Some(intent) = intent {
            self.dispatch(Msg::Intent(intent));
        }
    }

    /// `input` and `change`: the same control may fire both; the model takes the repeat as a no-op.
    fn on_field(&self, event: &Event) {
        if self.is_dispatching.get() {
            return;
        }
        let Some(path) = self.target_path(event) else {
            return;
        };
        let found = {
            let state = self.state.borrow();
            state.tree.as_ref().and_then(|tree| {
                patch::field_target(tree, &path)
                    .map(|hit| (hit.value, patch::control(hit.element), hit.path))
            })
        };
        let Some((field, control, element_path)) = found else {
            return;
        };
        let is_change = event.type_() == "change";
        let message = match control {
            patch::Control::Text | patch::Control::Select => self
                .dom
                .value_at(&element_path)
                .map(|value| Msg::Edit(field, value)),
            patch::Control::Checkbox => self
                .dom
                .is_checked_at(&element_path)
                .map(|is_on| Msg::Toggle(field, is_on)),
            // A radio is answered once, when it becomes the checked one of its group.
            patch::Control::Radio if is_change => match self.dom.is_checked_at(&element_path) {
                Some(true) => self
                    .dom
                    .value_at(&element_path)
                    .map(|value| Msg::Edit(field, value)),
                Some(false) | None => None,
            },
            patch::Control::Radio => None,
        };
        if let Some(message) = message {
            self.dispatch(message);
        }
    }

    fn on_popstate(&self) {
        if self.is_dispatching.get() {
            return;
        }
        let location = read_location(&self.window);
        let key = location_key(&location);
        {
            let mut state = self.state.borrow_mut();
            // A fragment that carries a token is a new link opened in this tab: handle it so the
            // token is used and removed from the address bar.
            if state.location_key == key && !location.fragment.contains("token=") {
                return;
            }
            state.location_key = key;
        }
        let route = Route::parse(&location.path, &location.query, &location.fragment);
        self.dispatch(Msg::LocationChanged(route));
    }

    pub(super) fn perform(&self, effect: Effect, focus: &mut Option<FocusTarget>) {
        match effect {
            Effect::Api { generation, call } => {
                self.start_request(generation, call, Purpose::Reply)
            }
            Effect::IssueOperation { generation, slot } => {
                self.start_request(generation, ApiCall::Operation, Purpose::Operation(slot));
            }
            Effect::PushUrl(path) => self.change_history(&path, true),
            Effect::ReplaceUrl(path) => self.change_history(&path, false),
            Effect::Leave(url) => self.leave(&url),
            Effect::CancelPending => self.cancel_pending(),
            Effect::Remember { attempt } => {
                if remember_checkout(&self.window, &attempt).is_err() {
                    self.dispatch(Msg::ReferenceNotKept);
                }
            }
            Effect::Forget { checkout } => {
                if forget_checkout(&self.window, checkout.as_deref()).is_err() {
                    self.dispatch(Msg::ReferenceNotKept);
                }
            }
            Effect::Bind { checkout } => {
                if bind_checkout(&self.window, &checkout).is_err() {
                    self.dispatch(Msg::ReferenceNotKept);
                }
            }
            Effect::Recall { checkout } => {
                match recall_checkout(&self.window, checkout.as_deref()) {
                    Ok(pending) => self.dispatch(Msg::Recalled(pending)),
                    Err(StorageRefused) => self.dispatch(Msg::ReferenceNotKept),
                }
            }
            Effect::RememberTableAction {
                session_id,
                pending,
            } => {
                let is_kept = remember_table_action(&self.window, &session_id, &pending).is_ok();
                if !is_kept {
                    refused("table action storage");
                }
                self.dispatch(Msg::TableActionKept {
                    session_id,
                    is_kept,
                });
            }
            Effect::PollAfter {
                generation,
                delay_ms,
            } => {
                if let Some(id) = self.start_timer(generation, delay_ms) {
                    let replaced = self.state.borrow_mut().poll_timer.replace(id);
                    if let Some(old) = replaced {
                        self.cancel_timer(old);
                    }
                }
            }
            Effect::CancelPoll => {
                let live = self.state.borrow_mut().poll_timer.clear();
                if let Some(old) = live {
                    self.cancel_timer(old);
                }
            }
            Effect::ForgetTableAction {
                session_id,
                account,
            } => {
                if forget_table_action(&self.window, &session_id, &account).is_err() {
                    refused("table action storage");
                }
            }
            Effect::ForgetOtherAccountActions {
                session_id,
                keep_account,
            } => {
                if forget_other_accounts(&self.window, &session_id, &keep_account).is_err() {
                    refused("table action storage");
                }
            }
            Effect::RecallTableAction {
                session_id,
                account,
            } => {
                let (own, has_other_account) =
                    recall_table_action(&self.window, &session_id, &account).unwrap_or_else(|_| {
                        refused("table action storage");
                        (None, false)
                    });
                self.dispatch(Msg::TableActionRecalled {
                    session_id,
                    own,
                    has_other_account,
                });
            }
            Effect::KeepLauncherKey(operation) => {
                if keep_launcher_key(&self.window, &operation).is_err() {
                    refused("launcher key storage");
                }
            }
            Effect::CheckLauncherKey(operation) => {
                // A key that cannot be read back counts as not kept: the host presses Start.
                let is_kept = kept_launcher_key(&self.window).is_ok_and(|kept| kept == operation);
                self.dispatch(Msg::LauncherKeyChecked { operation, is_kept });
            }
            Effect::After {
                generation,
                delay_ms,
            } => {
                self.start_timer(generation, delay_ms);
            }
            Effect::Focus(target) => *focus = Some(target),
            Effect::Title(title) => self.dom.set_title(&title),
            Effect::RememberLanguage(language) => {
                let kept = self
                    .window
                    .session_storage()
                    .ok()
                    .flatten()
                    .is_some_and(|storage| storage.set_item(LANGUAGE_KEY, language.code()).is_ok());
                if !kept {
                    refused("language");
                }
            }
            Effect::SetLanguage(language) => {
                if let Some(root) = self.window.document().and_then(|d| d.document_element())
                    && root.set_attribute("lang", language.code()).is_err()
                {
                    refused("language");
                }
            }
            Effect::CopyText(text) => copy_text(&self.window, &text),
            Effect::CopySecret(secret) => copy_text(&self.window, &secret.0),
            Effect::DownloadFile { filename, content } => {
                let is_started = download_text(&self.window, &filename, &content);
                self.enqueue(vec![Msg::FileSaveAttempted { is_started }]);
            }
            Effect::StartQrScanner { generation } => self.start_qr_scanner(generation),
            Effect::StopQrScanner => self.stop_qr_scanner(),
        }
    }

    fn change_history(&self, path: &str, is_push: bool) {
        let result = self.window.history().and_then(|history| {
            if is_push {
                history.push_state_with_url(&JsValue::NULL, "", Some(path))
            } else {
                history.replace_state_with_url(&JsValue::NULL, "", Some(path))
            }
        });
        if result.is_err() {
            refused("history");
            return;
        }
        self.state.borrow_mut().location_key = location_key(&read_location(&self.window));
    }

    fn leave(&self, url: &str) {
        if !patch::is_allowed_destination(url, self.state.borrow().model.credit_is_test_mode())
            || self.window.location().assign(url).is_err()
        {
            refused("navigation");
            self.dispatch(Msg::LeaveRefused);
        }
        // The kept attempt stays: the return for this checkout finds it, and it is dropped only
        // when that return resolves (a definite status).
    }
}

fn is_plain_left_click(event: &MouseEvent) -> bool {
    event.button() == 0
        && !event.ctrl_key()
        && !event.meta_key()
        && !event.shift_key()
        && !event.alt_key()
}
