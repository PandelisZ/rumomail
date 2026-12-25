use crate::{
    bridge,
    mailbox::{self, Mailbox},
};
use gpui::{prelude::*, *};
use gpui_mobile::android::jni;
use rumomail_core::{
    Account, AccountId, CancelToken, Error as MailError, Result as MailResult, ThreadKey,
    Timestamp,
    backend::LabelSpec,
    labels::ReservedLabel,
    model::{system_labels::*, *},
    mutation::{ActionReceipt, LabelDelta, MailAction},
    query::{AccountScope, MailboxView, PageRequest, ThreadQuery},
    service::{MailService, SendReceipt},
};
use rumomail_gmail::GmailService;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

mod views;

#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("RumoMail")
            .with_max_level(log::LevelFilter::Warn),
    );
    jni::install_panic_hook();
    let _platform = jni::init_platform(&app);
    let platform = jni::shared_platform().expect("Android platform");
    let dir = app.internal_data_path().expect("app data directory");
    let mail = Mailbox::open(&dir, Arc::new(bridge::Keystore));
    Application::with_platform(platform.into_rc()).run(move |cx| {
        let open = cx.open_window(WindowOptions::default(), move |window, cx| {
            cx.new(|cx| Root(mail.and_then(|m| MailView::new(m, window, cx)).ok()))
        });
        cx.spawn(async move |_| {
            if let Err(e) = open.await {
                log::error!("Cannot open window: {e}");
            }
        })
        .detach();
        cx.activate(true);
    });
}

struct Root(Option<MailView>);
impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &mut self.0 {
            Some(view) => view.render(window, cx),
            None => div()
                .size_full()
                .bg(rgb(BG))
                .text_color(rgb(0xffffff))
                .p_12()
                .child("Cannot open local mail. Check device storage and restart RumoMail."),
        }
    }
}
type Cx<'a> = Context<'a, Root>;

const ORANGE: u32 = 0xff995c;
const MUTED: u32 = 0xabaebb;
const LINE: u32 = 0x2b2e37;
const BG: u32 = 0x13151b;
const PANEL: u32 = 0x20232c;
const TABS: [(&str, &str); 3] = [
    (INBOX, "Inbox"),
    (STARRED, "Starred"),
    (ALL_MAIL, "All mail"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    List,
    Reader,
    Folders,
    More,
    Drafts,
    Outbox,
    Accounts,
    Labels,
    From,
    People,
    Settings,
}
#[derive(Clone)]
enum Cmd {
    Back,
    Go(Screen),
    Folder(String, MailboxView),
    Open(ThreadKey),
    Page(i32),
    Sync,
    Remote,
    Apply(MailAction),
    Undo,
    Search,
    Add,
    Switch(bool, AccountScope),
    Remove,
    NewLabel,
    NewShared,
    Compose(ComposeMode),
    From(AccountId),
    Edit(usize),
    Discard(usize),
    Retry,
    Cancel(usize),
    Download(usize, usize),
    Inspect(usize),
    Select,
    FindPeople,
    Vip(String, bool),
    Write(String),
    Signature,
    Alerts,
    Rule(rumomail_core::notify::NotifyRule),
    Quiet,
    Toggle(ThreadKey),
}
enum Undo {
    Action(ActionReceipt),
    Send(SendReceipt),
}
struct MailView {
    mail: Mailbox,
    demo: bool,
    scope: AccountScope,
    accounts: Vec<Account>,
    focus: FocusHandle,
    screen: Screen,
    title: String,
    view: MailboxView,
    page: u32,
    has_next: bool,
    rows: Vec<ThreadSummary>,
    detail: Option<ThreadDetail>,
    bodies: Vec<SharedString>,
    outbox_titles: Vec<String>,
    drafts: Vec<Draft>,
    outbox: Vec<rumomail_core::mutation::PendingMutation>,
    labels: Vec<Label>,
    shared: Vec<rumomail_core::shared::SharedLabel>,
    editing: Option<Draft>,
    creating: bool,
    discard: Option<Draft>,
    selecting: bool,
    contacts: Vec<rumomail_core::contacts::Contact>,
    filter: String,
    quiet: bool,
    back_drag: Option<f32>,
    pull: Option<f32>,
    restoring: Option<(Instant, f32)>,
    stable_bottom: f32,
    selected: Vec<ThreadKey>,
    toast: Option<(String, Instant)>,
    undo: Option<Undo>,
    busy: Option<&'static str>,
    motion: bool,
    transition: Option<(Instant, f32, f32)>,
    swipe: Option<(ThreadKey, f32)>,
    settling: Option<(ThreadKey, f32, Instant)>,
    scroll: ScrollHandle,
    remote: bool,
}

impl MailView {
    fn new(mail: Mailbox, window: &mut Window, cx: &mut Cx) -> MailResult<Self> {
        let accounts = mail.live.store().list_accounts()?;
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let events = mail.live.subscribe();
        let forms = bridge::listen();
        let mut view = Self {
            mail,
            demo: accounts.is_empty(),
            scope: AccountScope::All,
            accounts,
            focus,
            screen: Screen::List,
            title: "Inbox".into(),
            view: MailboxView::label(INBOX),
            page: 0,
            has_next: false,
            rows: vec![],
            detail: None,
            bodies: vec![],
            outbox_titles: vec![],
            drafts: vec![],
            outbox: vec![],
            labels: vec![],
            shared: vec![],
            editing: None,
            creating: false,
            discard: None,
            selecting: false,
            contacts: vec![],
            filter: String::new(),
            back_drag: None,
            pull: None,
            restoring: None,
            stable_bottom: 24.,
            quiet: false,
            selected: vec![],
            toast: None,
            undo: None,
            busy: None,
            motion: bridge::call(json!({"op":"motion"}))?.as_deref() != Some("off"),
            transition: None,
            swipe: None,
            settling: None,
            scroll: ScrollHandle::new(),
            remote: false,
        };
        view.quiet = view
            .mail
            .live
            .store()
            .get_setting("android.quiet")?
            .as_deref()
            == Some("1");
        view.refresh()?;
        cx.spawn(async move |root, cx| {
            while let Ok(value) = forms.recv().await {
                if root
                    .update(cx, |root, cx| {
                        if let Some(s) = &mut root.0 {
                            let res = s.response(value, cx);
                            s.finish(res, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |root, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let mut changed = false;
                let pending = std::iter::from_fn(|| events.try_recv().ok())
                    .take(256)
                    .collect::<Vec<_>>();
                if root
                    .update(cx, |root, cx| {
                        let Some(s) = &mut root.0 else { return };
                        if s.toast
                            .as_ref()
                            .is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(5))
                        {
                            s.toast = None;
                            s.undo = None;
                            cx.notify();
                        }
                        for event in pending {
                            changed = true;
                            use rumomail_core::ServiceEvent;
                            match event {
                                ServiceEvent::NewMail {
                                    account_id,
                                    message_ids,
                                } => {
                                    let _ = s.notify_mail(account_id, &message_ids);
                                }
                                ServiceEvent::LabelIdAssigned {
                                    account_id,
                                    local_id,
                                    label_id,
                                } if !s.demo
                                    && s.scope.includes(account_id)
                                    && s.view == MailboxView::Label(local_id.clone()) =>
                                {
                                    s.view = MailboxView::Label(label_id);
                                }
                                ServiceEvent::MutationFailed { message, .. } if !s.demo => {
                                    s.notice(message, None)
                                }
                                _ => {}
                            }
                        }
                        if changed && !s.demo {
                            if let Err(e) = s.refresh() {
                                s.notice(e.to_string(), None);
                            }
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Ok(view)
    }
    fn service(&self) -> Arc<GmailService> {
        if self.demo {
            self.mail.demo.clone()
        } else {
            self.mail.live.clone()
        }
    }
    fn account(&self) -> Option<AccountId> {
        if self.demo {
            return Some(self.mail.demo_id);
        }
        match self.scope {
            AccountScope::One(id) => Some(id),
            _ if self.accounts.len() == 1 => Some(self.accounts[0].id),
            _ => None,
        }
    }
    fn email(&self, id: AccountId) -> String {
        if self.demo {
            return "Demo account".into();
        }
        self.accounts
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.email.clone())
            .unwrap_or_default()
    }
    fn notify_mail(&self, id: AccountId, ids: &[rumomail_core::MessageId]) -> MailResult<()> {
        let store = self.mail.live.store();
        let Some(a) = store.get_account(id)? else {
            return Ok(());
        };
        let mut config = self.mail.live.config().notifications;
        config.quiet_hours.enabled = self.quiet;
        let minute = bridge::call(json!({"op":"minute"}))?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        for key in ids.iter().take(config.max_per_sync as usize) {
            let Some(m) = store.get_message(id, key)? else {
                continue;
            };
            if rumomail_core::notify::should_notify_sender(
                &config,
                a.notify,
                &[],
                &m.label_ids,
                minute,
                store.is_vip(&m.from.email)?,
            ) {
                bridge::call(
                    json!({"op":"notify","id":format!("{}-{}",id,m.thread_id),"title":m.from.display(),"body":m.subject}),
                )?;
            }
        }
        Ok(())
    }
    fn refresh(&mut self) -> MailResult<()> {
        let store = self.service().store();
        self.accounts = self.mail.live.store().list_accounts()?;
        if self.demo {
            self.mail.wake_demo()?;
        }
        if self.screen == Screen::People {
            let mut query = rumomail_core::contacts::ContactQuery::top(self.scope, 100);
            query.filter = self.filter.clone();
            self.contacts = store.list_contacts(&query)?;
        }
        if !self.remote {
            let page = store.list_threads(
                &ThreadQuery::new(self.scope, self.view.clone()),
                &PageRequest::offset(self.page as u64 * 50, 50),
            )?;
            self.has_next = page.next.is_some();
            self.rows = page.threads;
        }
        if let Some(detail) = &self.detail {
            let next = store.get_thread(&detail.summary.key)?;
            if next.as_ref().is_some_and(|d| d.messages != detail.messages) {
                self.bodies.clear();
            }
            self.detail = next;
            if let Some(d) = &self.detail {
                if self.bodies.is_empty() {
                    // Compute once per message revision, never on animation frames.
                    self.bodies = d
                        .messages
                        .iter()
                        .map(|m| {
                            let text = m
                                .body
                                .as_ref()
                                .map(rumomail_gmail::mime::render::quotable_text)
                                .unwrap_or_else(|| m.message.snippet.clone());
                            SharedString::from(text)
                        })
                        .collect();
                }
            } else {
                self.screen = Screen::List;
            }
        }
        if matches!(
            self.screen,
            Screen::Drafts | Screen::Outbox | Screen::Folders
        ) {
            self.outbox = store
                .list_mutations(self.scope)?
                .into_iter()
                .filter(|m| m.shows_in_outbox())
                .collect();
            let drafts = store.list_drafts(self.scope)?;
            self.outbox_titles = self
                .outbox
                .iter()
                .map(|m| {
                    let title = drafts
                        .iter()
                        .find(|d| {
                            d.account_id == m.account_id && Some(&d.id) == m.mutation.draft_id()
                        })
                        .map(|d| d.title());
                    title.unwrap_or_else(|| m.mutation.title())
                })
                .collect();
            self.drafts = drafts
                .into_iter()
                .filter(|d| {
                    !self.outbox.iter().any(|m| {
                        m.account_id == d.account_id
                            && m.mutation.is_send()
                            && m.mutation.draft_id() == Some(&d.id)
                    })
                })
                .collect();
        }
        if matches!(self.screen, Screen::Folders | Screen::Labels) {
            let id = self
                .detail
                .as_ref()
                .map(|d| d.summary.key.account_id)
                .or(self.account());
            self.shared = store.list_shared_labels()?;
            self.labels = match id {
                Some(id) => store
                    .list_labels(id)?
                    .into_iter()
                    .filter(|l| l.kind == LabelKind::User)
                    .collect(),
                None => vec![],
            };
        }
        Ok(())
    }
    fn notice(&mut self, text: impl Into<String>, undo: Option<Undo>) {
        self.toast = Some((text.into(), Instant::now()));
        self.undo = undo;
    }
    fn finish(&mut self, result: MailResult<()>, cx: &mut Cx) {
        if let Err(e) = result.and(self.refresh()) {
            self.notice(e.to_string(), None);
        }
        cx.notify();
    }
    fn go(&mut self, screen: Screen) {
        if screen == self.screen && screen == Screen::Reader {
            return;
        }
        let back = screen == Screen::List
            || (screen == Screen::Reader && self.detail.is_some() && self.screen != Screen::List);
        self.transition = Some((
            Instant::now(),
            if back {
                -32.
            } else if screen == Screen::Reader {
                84.
            } else {
                0.
            },
            if !back && screen != Screen::Reader {
                42.
            } else {
                0.
            },
        ));
        self.back_drag = None;
        self.pull = None;
        self.restoring = None;
        self.screen = screen;
        if screen == Screen::List {
            self.detail = None;
            self.bodies.clear();
        }
        self.swipe = None;
        self.settling = None;
    }
    fn folder(&mut self, title: String, view: MailboxView) {
        self.go(Screen::List);
        let index = |v: &MailboxView| {
            TABS.iter()
                .position(|(id, _)| v == &MailboxView::label(id))
                .unwrap_or(3)
        };
        let direction = if index(&view) > index(&self.view) {
            1.
        } else {
            -1.
        };
        self.transition = Some((Instant::now(), direction * 36., 0.));
        self.title = title;
        self.view = view;
        self.page = 0;
        self.scroll = ScrollHandle::new();
        self.remote = false;
        self.selecting = false;
        self.selected.clear();
    }
    fn back(&mut self) {
        if self.selecting {
            self.selecting = false;
            self.selected.clear();
            return;
        }
        match self.screen {
            Screen::More | Screen::Labels => self.go(Screen::Reader),
            Screen::People | Screen::Drafts | Screen::Outbox => self.go(Screen::Folders),
            Screen::Settings => self.go(Screen::Accounts),
            Screen::List => self.folder("Inbox".into(), MailboxView::label(INBOX)),
            _ => self.go(Screen::List),
        }
    }

    fn background<T: Send + 'static>(
        &mut self,
        cx: &mut Cx,
        label: &'static str,
        job: impl FnOnce() -> MailResult<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T) -> MailResult<()> + 'static,
    ) {
        self.busy = Some(label);
        let task = cx.background_executor().spawn(async move { job() });
        cx.spawn(async move |root, cx| {
            let result = task.await;
            let _ = root.update(cx, |root, cx| {
                if let Some(s) = &mut root.0 {
                    s.busy = None;
                    let res = result.and_then(|v| done(s, v));
                    s.finish(res, cx);
                }
            });
        })
        .detach();
    }

    fn execute(&mut self, cmd: Cmd, cx: &mut Cx) -> MailResult<()> {
        let svc = self.service();
        match cmd {
            Cmd::Back => self.back(),
            Cmd::Go(screen) => self.go(screen),
            Cmd::Select => {
                self.selecting = true;
                self.selected.clear();
            }
            Cmd::FindPeople => {
                bridge::call(
                    json!({"op":"people","title":"Find contacts","fields":["Name or email"],"Name or email":self.filter,"accept":"Search"}),
                )?;
            }
            Cmd::Vip(email, enabled) => {
                svc.set_vip(&email, enabled)?;
            }
            Cmd::Write(email) => {
                if let Some(id) = self.account() {
                    let mut draft = svc.new_draft(id)?;
                    draft.to = vec![Address::bare(email)];
                    self.compose(draft)?;
                }
            }
            Cmd::Signature => {
                if let Some(id) = self.account()
                    && let Some(a) = svc.store().get_account(id)?
                {
                    bridge::call(
                        json!({"op":"signature","title":"Sender details","fields":["Display name","Signature"],"Display name":a.display_name,"Signature":a.signature,"accept":"Save"}),
                    )?;
                }
            }
            Cmd::Rule(rule) => {
                if let Some(id) = self.account()
                    && let Some(mut a) = svc.store().get_account(id)?
                {
                    a.notify = rule;
                    svc.update_account(&a)?;
                }
            }
            Cmd::Quiet => {
                self.mail
                    .live
                    .store()
                    .set_setting("android.quiet", if self.quiet { "0" } else { "1" })?;
                self.quiet = !self.quiet;
            }
            Cmd::Alerts => {
                bridge::call(json!({"op":"alerts"}))?;
            }
            Cmd::Toggle(key) => {
                if self.selected.contains(&key) {
                    self.selected.retain(|k| k != &key);
                } else {
                    self.selected.push(key);
                }
            }
            Cmd::Folder(title, view) => self.folder(title, view),
            Cmd::Page(delta) => {
                self.page = self.page.saturating_add_signed(delta);
                self.scroll = ScrollHandle::new();
                self.go(Screen::List);
            }
            Cmd::Switch(demo, scope) => {
                self.scope = scope;
                self.demo = demo;
                self.undo = None;
                self.toast = None;
                self.folder("Inbox".into(), MailboxView::label(INBOX));
            }
            Cmd::Sync => {
                svc.sync_now(match self.scope {
                    AccountScope::One(id) => Some(id),
                    _ => None,
                });
                self.notice("Sync requested", None);
            }
            Cmd::Search => {
                bridge::call(
                    json!({"op":"search","title":"Search mail","fields":["Search"],"Search":match &self.view{MailboxView::Search(q)=>q.as_str(),_=>""},"note":"Try from:maya, is:unread or a subject","accept":"Search"}),
                )?;
            }
            Cmd::Remote => {
                if let (Some(id), MailboxView::Search(q)) = (self.account(), self.view.clone()) {
                    let original = self.view.clone();
                    self.background(
                        cx,
                        "Searching Gmail…",
                        move || svc.search_remote(id, &q, &PageRequest::top(50), None),
                        move |s, (page, _)| {
                            if s.demo || s.view != original || s.account() != Some(id) {
                                return Ok(());
                            }
                            s.remote = true;
                            s.has_next = false;
                            s.rows = page.threads;
                            s.scroll = ScrollHandle::new();
                            Ok(())
                        },
                    );
                }
            }
            Cmd::Add => {
                bridge::call(
                    json!({"op":"add","title":"Add Gmail account","note":"Use a Google app password, not your regular password. RumoMail connects directly to Gmail over IMAP and SMTP.","fields":["Email","App password"],"accept":"Connect"}),
                )?;
            }
            Cmd::Remove => {
                if let Some(id) = self.account() {
                    bridge::call(
                        json!({"op":"remove","title":"Remove account?","note":format!("Remove {} and its local drafts and pending changes from this device?",self.email(id)),"accept":"Remove"}),
                    )?;
                }
            }
            Cmd::NewShared => {
                bridge::call(
                    json!({"op":"shared","title":"New shared label","fields":["Name"],"note":"Link a matching label or create it in every connected account.","accept":"Create"}),
                )?;
            }
            Cmd::NewLabel => {
                bridge::call(
                    json!({"op":"label","title":"New label","fields":["Name"],"accept":"Create"}),
                )?;
            }
            Cmd::Open(key) => {
                let Some(detail) = svc.store().get_thread(&key)? else {
                    return Ok(());
                };
                if detail.summary.unread {
                    svc.apply(&MailAction::SetRead {
                        threads: vec![key.clone()],
                        read: true,
                    })?;
                }
                let missing = detail.messages.iter().any(|m| m.body.is_none());
                self.bodies.clear();
                self.detail = Some(detail);
                self.go(Screen::Reader);
                if missing && !self.demo {
                    self.background(
                        cx,
                        "Loading message…",
                        move || svc.load_thread(&key),
                        |s, d| {
                            if !s.demo
                                && s.detail
                                    .as_ref()
                                    .is_some_and(|t| t.summary.key == d.summary.key)
                            {
                                s.bodies.clear();
                                s.detail = Some(d);
                            }
                            Ok(())
                        },
                    );
                }
            }
            Cmd::Apply(action) => {
                if action.threads().is_empty() {
                    return Ok(());
                }
                let receipt = svc.apply(&action)?;
                if receipt.affected > 0 {
                    self.notice(action.describe(), Some(Undo::Action(receipt)));
                }
                self.selecting = false;
                self.selected.clear();
                if matches!(
                    action,
                    MailAction::SetStarred { .. }
                        | MailAction::SetImportant { .. }
                        | MailAction::ModifyLabels { .. }
                        | MailAction::ModifySharedLabels { .. }
                ) {
                    if self.detail.is_some() && self.screen != Screen::Labels {
                        self.go(Screen::Reader);
                    }
                } else if self.screen != Screen::List {
                    self.go(Screen::List);
                }
                if self.remote {
                    self.remote = false;
                }
            }
            Cmd::Undo => {
                match self.undo.take() {
                    Some(Undo::Action(r)) => svc.undo(&r)?,
                    Some(Undo::Send(r)) => {
                        self.background(
                            cx,
                            "Cancelling…",
                            move || svc.undo_send(&r),
                            |s, cancelled| {
                                s.notice(
                                    if cancelled {
                                        "Send cancelled"
                                    } else {
                                        "Message already left the outbox"
                                    },
                                    None,
                                );
                                Ok(())
                            },
                        );
                        return Ok(());
                    }
                    None => return Ok(()),
                }
                self.notice("Undone", None);
            }
            Cmd::Compose(mode) => {
                let draft = if mode == ComposeMode::New {
                    let Some(id) = self.account() else {
                        self.go(Screen::From);
                        return Ok(());
                    };
                    svc.new_draft(id)?
                } else {
                    let Some(d) = &self.detail else { return Ok(()) };
                    let Some(last) = d.messages.iter().rev().find(|m| !m.message.is_draft()) else {
                        return Ok(());
                    };
                    svc.new_reply(&d.summary.key, &last.message.id, mode)?
                };
                self.compose(draft)?;
            }
            Cmd::From(id) => {
                self.go(Screen::List);
                self.compose(svc.new_draft(id)?)?;
            }
            Cmd::Edit(i) => {
                if let Some(d) = self.drafts.get(i) {
                    self.compose(d.clone())?;
                    self.creating = false;
                }
            }
            Cmd::Discard(i) => {
                self.discard = self.drafts.get(i).cloned();
                bridge::call(
                    json!({"op":"discard","title":"Discard this draft?","accept":"Discard"}),
                )?;
            }
            Cmd::Retry => {
                let n = svc.retry_all_failed(self.scope)?;
                self.notice(format!("Retrying {n} changes"), None);
            }
            Cmd::Cancel(i) => {
                if let Some(m) = self.outbox.get(i)
                    && let (Some(draft_id), Some(sends_at)) =
                        (m.mutation.draft_id(), m.mutation.sends_at())
                {
                    let receipt = SendReceipt {
                        account_id: m.account_id,
                        draft_id: draft_id.clone(),
                        sends_at,
                        mutation_id: m.id,
                    };
                    self.background(
                        cx,
                        "Cancelling…",
                        move || svc.undo_send(&receipt),
                        |s, cancelled| {
                            s.notice(
                                if cancelled {
                                    "Send cancelled"
                                } else {
                                    "Message already left the outbox"
                                },
                                None,
                            );
                            Ok(())
                        },
                    );
                }
            }
            Cmd::Inspect(i) => {
                if let Some(d) = &self.detail
                    && let Some(m) = d.messages.get(i)
                    && let Some(body) = self.bodies.get(i)
                {
                    let mut links = vec![];
                    if let Some(b) = &m.body {
                        for block in svc.render_body(b).blocks {
                            if let BodyBlock::Button { link, .. } = block.parts().1 {
                                links.push(link.clone());
                            }
                            if let Some(spans) = block.spans() {
                                links.extend(spans.iter().filter_map(|span| span.link.clone()));
                            }
                        }
                    }
                    links.retain(|url| url.starts_with("https://") || url.starts_with("http://"));
                    links.sort();
                    links.dedup();
                    links.truncate(100);
                    bridge::call(
                        json!({"op":"inspect","title":m.message.from.email,"note":body.as_ref(),"links":links,"accept":"Done"}),
                    )?;
                }
            }
            Cmd::Download(i, j) => {
                if let Some(m) = self.detail.as_ref().and_then(|t| t.messages.get(i))
                    && let Some(a) = m.message.attachments.get(j)
                {
                    let id = m.message.id.clone();
                    let account = m.message.account_id;
                    let part = a.part_id.clone();
                    let name = a.filename.clone();
                    self.background(
                        cx,
                        "Downloading…",
                        move || svc.fetch_attachment(account, &id, &part, &CancelToken::new()),
                        move |_, path| {
                            bridge::call(json!({"op":"save","path":path,"name":name}))?;
                            Ok(())
                        },
                    );
                }
            }
        }
        Ok(())
    }
    fn compose(&mut self, d: Draft) -> MailResult<()> {
        let list = |a: &[Address]| {
            a.iter()
                .map(|a| a.email.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut p = json!({"op":"compose","title":if d.mode==ComposeMode::New{"New message"}else{"Compose"},
            "note":format!("From {}",self.email(d.account_id)),"fields":["To","Cc","Bcc","Subject","Message"],
            "To":list(&d.to),"Cc":list(&d.cc),"Bcc":list(&d.bcc),"Subject":d.subject,"Message":d.body,
            "attachments":d.attachments,"demo":self.demo,"accept":"Send"});
        if let Some(quote) = &d.quoted {
            p["quote"] = json!(quote);
        }
        if let Some(rich) = &d.rich
            && let [BodyBlock::Paragraph { spans }] = rich.blocks.as_slice()
        {
            p["runs"] = json!(spans);
        }
        if self.demo {
            p["note"] = json!("Demo account • Drafts stay on this device. Add Gmail to send.");
            p["accept"] = json!("Save draft");
        }
        self.creating = true;
        self.editing = Some(d);
        bridge::call(p)?;
        Ok(())
    }

    fn response(&mut self, p: Value, cx: &mut Cx) -> MailResult<()> {
        let text = |k: &str| p[k].as_str().unwrap_or_default();
        let svc = self.service();
        match text("op") {
            "people" => {
                self.filter = text("Name or email").trim().into();
            }
            "signature" => {
                if let Some(id) = self.account()
                    && let Some(mut a) = svc.store().get_account(id)?
                {
                    a.display_name = text("Display name").trim().into();
                    a.signature = text("Signature").into();
                    svc.update_account(&a)?;
                    self.notice("Sender details updated", None);
                }
            }
            "search" => {
                let query = text("Search").trim();
                if query.is_empty() {
                    self.folder("Inbox".into(), MailboxView::label(INBOX));
                } else {
                    self.folder(query.into(), MailboxView::Search(query.into()));
                }
            }
            "add" => {
                let request = mailbox::gmail_request(text("Email"), text("App password"))?;
                let live = self.mail.live.clone();
                self.background(
                    cx,
                    "Checking Gmail access…",
                    move || mailbox::connect(&live, &request),
                    |s, a| {
                        s.demo = false;
                        s.scope = AccountScope::One(a.id);
                        s.folder("Inbox".into(), MailboxView::label(INBOX));
                        s.notice("Account connected", None);
                        Ok(())
                    },
                );
            }
            "remove" if !self.demo => {
                if let Some(id) = self.account() {
                    self.background(
                        cx,
                        "Removing account…",
                        move || svc.remove_account(id),
                        |s, ()| {
                            s.demo = s.mail.live.store().list_accounts()?.is_empty();
                            s.scope = AccountScope::All;
                            s.folder("Inbox".into(), MailboxView::label(INBOX));
                            s.notice("Account removed", None);
                            Ok(())
                        },
                    );
                }
            }
            "shared" if !self.demo => {
                let accounts = self.accounts.iter().map(|a| a.id).collect::<Vec<_>>();
                svc.create_shared_label(
                    &rumomail_core::shared::SharedLabelSpec {
                        name: text("Name").trim().into(),
                        color: None,
                    },
                    &accounts,
                )?;
                self.notice("Shared label created", None);
            }
            "label" => {
                if let Some(id) = self
                    .detail
                    .as_ref()
                    .map(|d| d.summary.key.account_id)
                    .or(self.account())
                {
                    svc.create_label(
                        id,
                        &LabelSpec {
                            name: text("Name").trim().into(),
                            color: None,
                            show_in_sidebar: true,
                        },
                    )?;
                    self.notice("Label created", None);
                }
            }
            "discard" => {
                if let Some(d) = self.discard.take() {
                    svc.discard_draft(d.account_id, &d.id)?;
                    self.notice("Draft discarded", None);
                }
            }
            "cancel" => {
                if let Some(d) = self.editing.take()
                    && self.creating
                {
                    svc.store().delete_draft(d.account_id, &d.id)?;
                }
            }
            "compose" => {
                if let Some(mut d) = self.editing.take() {
                    if !self.demo && !self.accounts.iter().any(|a| a.id == d.account_id) {
                        return Err(MailError::Invalid("Account is no longer connected".into()));
                    }
                    d.subject = text("Subject").into();
                    let spans: Vec<TextSpan> = serde_json::from_value(p["runs"].clone())
                        .map_err(|_| MailError::Invalid("Check message formatting".into()))?;
                    d.set_rich(rumomail_core::richtext::RichText {
                        blocks: vec![BodyBlock::Paragraph { spans }],
                    });
                    d.attachments = serde_json::from_value(p["attachments"].clone())
                        .map_err(|_| MailError::Invalid("Check attachments".into()))?;
                    let mut invalid = false;
                    for (field, values) in
                        [("To", &mut d.to), ("Cc", &mut d.cc), ("Bcc", &mut d.bcc)]
                    {
                        match mailbox::addresses(text(field)) {
                            Ok(v) => *values = v,
                            Err(_) => {
                                *values = vec![];
                                invalid = true;
                            }
                        }
                    }
                    if invalid {
                        svc.store().save_draft(&d)?;
                        self.notice(
                            "Saved locally without invalid addresses. Check recipients in Drafts.",
                            None,
                        );
                        return Ok(());
                    }
                    if !self.demo && p["send"] == true {
                        svc.save_draft(&d)?;
                        let receipt = if let Some(time) = p["time"].as_i64() {
                            svc.schedule_send(&d, Timestamp(time))?
                        } else {
                            svc.send_draft(&d)?
                        };
                        self.notice(
                            if p["time"].is_number() {
                                "Scheduled"
                            } else {
                                "Queued for sending"
                            },
                            Some(Undo::Send(receipt)),
                        );
                        self.go(Screen::List);
                    } else {
                        svc.save_draft(&d)?;
                        self.notice("Draft saved", None);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
