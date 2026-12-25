use super::*;

fn stack() -> Div {
    div().flex().flex_col().size_full()
}
fn bar() -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px_2()
        .flex_shrink_0()
}
fn heading(title: impl Into<SharedString>) -> Div {
    div()
        .font_family("Noto Serif")
        .font_weight(FontWeight::BOLD)
        .text_size(px(24.))
        .child(title.into())
}
fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_color(rgb(MUTED))
        .text_size(px(14.))
        .child(text.into())
}
fn options() -> Stateful<Div> {
    div()
        .id("options")
        .flex_1()
        .overflow_y_scroll()
        .px_4()
        .py_2()
}
fn age(time: Timestamp) -> String {
    let min = Timestamp::now().since(time).as_secs() / 60;
    match min {
        0 => "Now".into(),
        1..60 => format!("{min}m"),
        60..1440 => format!("{}h", min / 60),
        _ => format!("{}d", min / 1440),
    }
}

impl MailView {
    fn control(&self, id: impl Into<ElementId>, cmd: Cmd, cx: &mut Cx) -> Stateful<Div> {
        div()
            .id(id)
            .focusable()
            .role(Role::Button)
            .tab_stop(true)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|s| s.border_color(rgb(ORANGE)))
            .active(|s| s.bg(rgb(LINE)))
            .on_click(cx.listener(move |root, _, window, cx| {
                if let Some(s) = &mut root.0 {
                    let result = s.execute(cmd.clone(), cx);
                    s.focus.focus(window, cx);
                    s.finish(result, cx);
                }
            }))
    }

    fn button(&self, name: &'static str, cmd: Cmd, cx: &mut Cx) -> Stateful<Div> {
        self.control(name, cmd, cx)
            .text_size(px(15.))
            .text_color(rgb(ORANGE))
            .rounded_lg()
            .h(px(49.))
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .child(name)
    }

    fn option(&self, name: impl Into<String>, cmd: Cmd, cx: &mut Cx) -> Stateful<Div> {
        let name = name.into();
        self.control(SharedString::from(name.clone()), cmd, cx)
            .w_full()
            .py_4()
            .px_2()
            .rounded_lg()
            .child(name)
    }
    fn top(&self, title: &'static str, cx: &mut Cx) -> Div {
        bar()
            .pr_5()
            .py_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(self.button("‹ Back", Cmd::Back, cx))
            .child(heading(title))
    }

    // GPUI locks the gesture axis at the pan threshold. Only intercept
    // vertical motion at the top of the mailbox and horizontal reader pans.
    fn pan(&mut self, e: &ScrollEvent, cx: &mut Cx) {
        let ScrollDelta::Pixels(delta) = e.delta else {
            return;
        };
        let (x, y) = (f32::from(delta.x), f32::from(delta.y));
        let ended = matches!(e.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled);
        if e.touch_phase == TouchPhase::Started {
            self.back_drag = None;
            self.pull = None;
            if self.screen == Screen::Reader && x > y.abs() * 1.5 {
                self.back_drag = Some(0.);
                self.transition = None;
            } else if self.screen == Screen::List
                && !self.demo
                && !self.selecting
                && self.scroll.offset().y >= px(0.)
                && y > x.abs() * 1.5
            {
                self.pull = Some(0.);
            }
        }
        if let Some(dx) = self.back_drag {
            let dx = (dx + x).clamp(0., 340.);
            self.back_drag = Some(dx);
            if ended {
                self.back_drag = None;
                if e.touch_phase == TouchPhase::Ended && dx >= 105. {
                    self.back();
                    self.finish(Ok(()), cx);
                } else {
                    self.transition = Some((Instant::now(), dx, 0.));
                }
            }
        } else if let Some(dy) = self.pull {
            let dy = (dy + y * 0.45).clamp(0., 82.);
            self.pull = Some(dy);
            if ended {
                self.pull = None;
                self.restoring = Some((Instant::now(), dy));
                if e.touch_phase == TouchPhase::Ended && dy >= 54. {
                    let result = self.execute(Cmd::Sync, cx);
                    self.finish(result, cx);
                }
            }
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn swipe_row(&mut self, key: &ThreadKey, event: &ScrollEvent, cx: &mut Cx) {
        let ScrollDelta::Pixels(delta) = event.delta else {
            return;
        };
        let x = f32::from(delta.x);
        if self.selecting || self.pull.is_some() {
            return;
        }
        if event.touch_phase == TouchPhase::Started {
            self.swipe = None;
            if x.abs() > f32::from(delta.y).abs() * 1.4 {
                self.swipe = Some((key.clone(), 0.));
                self.settling = None;
            }
        }
        let Some((target, offset)) = &mut self.swipe else {
            return;
        };
        if target != key {
            return;
        }
        cx.stop_propagation();
        let old = *offset;
        *offset = (*offset + x).clamp(-145., 145.);
        let dx = *offset;
        if dx.abs() >= 84. && old.abs() < 84. {
            let _ = bridge::call(json!({"op":"tick"}));
        }
        if matches!(event.touch_phase, TouchPhase::Cancelled | TouchPhase::Ended) {
            self.swipe = None;
            if event.touch_phase == TouchPhase::Ended
                && dx.abs() >= 84.
                && let Some(row) = self.rows.iter().find(|r| &r.key == key)
            {
                let threads = vec![key.clone()];
                let action = if dx > 0. {
                    MailAction::SetRead {
                        threads,
                        read: row.unread,
                    }
                } else if row.has_label(INBOX) {
                    MailAction::Archive { threads }
                } else {
                    MailAction::Unarchive { threads }
                };
                let result = self.execute(Cmd::Apply(action), cx);
                self.finish(result, cx);
            }
            self.settling = Some((key.clone(), dx, Instant::now()));
        }
        cx.notify();
    }

    fn row(&self, i: usize, row: &ThreadSummary, cx: &mut Cx) -> Div {
        let name = row
            .participants
            .first()
            .map(|a| a.display())
            .unwrap_or("Unknown");
        let initials = name
            .split_whitespace()
            .take(2)
            .filter_map(|s| s.chars().next())
            .collect::<String>();
        let color = [0xffb68c, 0xbcb1ff, 0x8cdad0, 0xf1a7c8, 0x96c9ff][name.len() % 5];
        let selected = self.selected.contains(&row.key);
        let key = row.key.clone();
        let mut dx = self
            .swipe
            .as_ref()
            .filter(|(k, _)| k == &key)
            .map_or(0., |(_, x)| *x);
        if self.motion
            && let Some((k, offset, t)) = &self.settling
            && k == &key
        {
            let progress = (t.elapsed().as_secs_f32() / 0.24).min(1.);
            dx = offset * (1. - progress).powi(3) * (1. - 1.8 * progress);
        }
        let mut head = div()
            .flex()
            .items_center()
            .gap_2()
            .when(row.unread, |s| {
                s.child(div().size(px(7.)).rounded_full().bg(rgb(ORANGE)))
            })
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .when(row.unread, |s| s.font_weight(FontWeight::BOLD))
                    .child(name.to_owned()),
            );
        if row.message_count > 1 {
            head = head.child(caption(row.message_count.to_string()));
        }
        if row.has_attachments {
            head = head.child(caption("File"));
        }
        if row.starred {
            head = head.child(div().text_color(rgb(ORANGE)).child("★"));
        }
        head = head.child(caption(age(row.last_date)));
        let cmd = if !self.selecting {
            Cmd::Open(key.clone())
        } else {
            Cmd::Toggle(key.clone())
        };
        let mut wrapper = div()
            .relative()
            .w_full()
            .overflow_hidden()
            .on_scroll(cx.listener(move |root, e: &ScrollEvent, _, cx| {
                if let Some(s) = &mut root.0 {
                    s.swipe_row(&key, e, cx);
                }
            }));
        if dx.abs() > 0.1 {
            let label = if dx > 0. {
                if row.unread { "Read" } else { "Unread" }
            } else if row.has_label(INBOX) {
                "Archive"
            } else {
                "Inbox"
            };
            wrapper = wrapper.child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .px_4()
                    .when(dx < 0., |s| s.justify_end())
                    .bg(rgb(if dx < 0. { 0x356f60 } else { 0x3f5798 }))
                    .opacity(if dx.abs() >= 84. { 1. } else { 0.62 })
                    .child(label),
            );
        }
        wrapper
            .child(
                self.control(("mail", i), cmd, cx)
                    .relative()
                    .left(px(dx))
                    .w_full()
                    .bg(rgb(if selected { PANEL } else { BG }))
                    .flex()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .child(
                        div()
                            .mt_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(42.))
                            .rounded_full()
                            .bg(rgb(color).opacity(0.16))
                            .text_color(rgb(color))
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .child(if selected {
                                "✓".to_string()
                            } else {
                                initials
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(head)
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(15.))
                                    .when(row.unread, |s| s.font_weight(FontWeight::BOLD))
                                    .child(if row.subject.is_empty() {
                                        "(No subject)".to_string()
                                    } else {
                                        row.subject.clone()
                                    }),
                            )
                            .child(caption(row.snippet.clone()).truncate()),
                    ),
            )
            .child(div().ml(px(72.)).h(px(1.)).bg(rgb(LINE)))
    }

    fn list(&self, cx: &mut Cx) -> Div {
        let account = self
            .account()
            .map(|id| self.email(id))
            .unwrap_or_else(|| "All accounts".into());
        let header = bar().pl_5().pt_2().child(heading("RumoMail")).child(
            self.control("account", Cmd::Go(Screen::Accounts), cx)
                .max_w(relative(0.57))
                .truncate()
                .py_3()
                .px_2()
                .text_size(px(14.))
                .text_color(rgb(ORANGE))
                .child(format!("{account}  ›")),
        );
        let mut tabs = bar()
            .font_family("Noto Serif")
            .border_b_1()
            .border_color(rgb(LINE));
        if TABS.iter().any(|(l, _)| self.view == MailboxView::label(l)) {
            for (label, name) in TABS {
                let current = self.view == MailboxView::label(label);
                tabs = tabs.child(
                    self.control(
                        label,
                        Cmd::Folder(name.into(), MailboxView::label(label)),
                        cx,
                    )
                    .flex_1()
                    .py_4()
                    .text_center()
                    .when(current, |s| s.font_weight(FontWeight::BOLD))
                    .when(!current, |s| s.text_color(rgb(MUTED)))
                    .child(name),
                );
            }
        } else {
            tabs = tabs.child(self.button("‹ Inbox", Cmd::Back, cx)).child(
                div()
                    .flex_1()
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .child(self.title.clone()),
            );
            if matches!(self.view, MailboxView::Search(_))
                && !self.demo
                && self.account().is_some()
                && !self.remote
            {
                tabs = tabs.child(self.button("Search Gmail", Cmd::Remote, cx));
            }
        }
        let mut rows = div()
            .id("rows")
            .track_scroll(&self.scroll)
            .restrict_scroll_to_axis()
            .flex_1()
            .overflow_y_scroll();
        for (i, row) in self.rows.iter().enumerate() {
            rows = rows.child(self.row(i, row, cx));
        }
        if self.rows.is_empty() {
            rows = rows.child(
                caption(if self.remote {
                    "No Gmail results"
                } else if matches!(self.view, MailboxView::Search(_)) {
                    "No matching messages on this device"
                } else {
                    "No conversations here"
                })
                .p_6()
                .text_center(),
            );
        }
        if self.has_next || self.page > 0 {
            rows = rows.child(
                bar()
                    .when(self.page > 0, |s| {
                        s.child(self.button("Newer", Cmd::Page(-1), cx))
                    })
                    .when(self.has_next, |s| {
                        s.child(self.button("Older", Cmd::Page(1), cx))
                    }),
            );
        }
        let mut foot = bar().py_2().border_t_1().border_color(rgb(LINE));
        if !self.selecting {
            foot = foot
                .child(self.button("Folders", Cmd::Go(Screen::Folders), cx))
                .child(self.button("Search", Cmd::Search, cx))
                .when(!self.rows.is_empty(), |s| {
                    s.child(self.button("Select", Cmd::Select, cx))
                })
                .child(
                    self.button("Compose", Cmd::Compose(ComposeMode::New), cx)
                        .bg(rgb(ORANGE))
                        .text_color(rgb(BG))
                        .rounded_2xl(),
                );
        } else {
            if self.selected.is_empty() {
                return stack().child(header).child(tabs).child(rows).child(
                    foot.child(self.button("Done", Cmd::Back, cx))
                        .child(caption("Tap conversations to select").pr_3()),
                );
            }
            let threads = self.selected.clone();
            foot = foot
                .child(self.button("Done", Cmd::Back, cx))
                .child(caption(threads.len().to_string()))
                .child(self.button(
                    "Read",
                    Cmd::Apply(MailAction::SetRead {
                        threads: threads.clone(),
                        read: true,
                    }),
                    cx,
                ))
                .child(self.button(
                    "Archive",
                    Cmd::Apply(MailAction::Archive {
                        threads: threads.clone(),
                    }),
                    cx,
                ))
                .child(self.button("Trash", Cmd::Apply(MailAction::Trash { threads }), cx));
        }
        stack().child(header).child(tabs).child(rows).child(foot)
    }

    fn reader(&self, d: &ThreadDetail, cx: &mut Cx) -> Div {
        let row = &d.summary;
        let threads = vec![row.key.clone()];
        let mut top = bar()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(self.button("‹ Back", Cmd::Back, cx))
            .child(self.button(
                if row.starred { "Unstar" } else { "Star" },
                Cmd::Apply(MailAction::SetStarred {
                    threads: threads.clone(),
                    starred: !row.starred,
                }),
                cx,
            ));
        let (name, action) = if row.has_label(TRASH) {
            ("Restore", MailAction::Untrash { threads })
        } else if row.has_label(SPAM) {
            ("Not spam", MailAction::UnmarkSpam { threads })
        } else if row.has_label(INBOX) {
            ("Archive", MailAction::Archive { threads })
        } else {
            ("Inbox", MailAction::Unarchive { threads })
        };
        top = top
            .child(self.button(name, Cmd::Apply(action), cx))
            .child(self.button("More", Cmd::Go(Screen::More), cx));
        let mut body = div()
            .id("reader")
            .flex_1()
            .overflow_y_scroll()
            .p_5()
            .child(heading(row.subject.clone()));
        for (i, item) in d.messages.iter().enumerate() {
            let m = &item.message;
            let text = self
                .bodies
                .get(i)
                .cloned()
                .unwrap_or_else(|| m.snippet.clone().into());
            body = body
                .child(
                    bar()
                        .px_0()
                        .mt_6()
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .font_weight(FontWeight::BOLD)
                                .child(m.from.display().to_owned()),
                        )
                        .child(caption(age(m.date))),
                )
                .child(caption(m.from.email.clone()))
                .child(
                    caption(format!(
                        "To  {}",
                        m.to.iter()
                            .map(|a| a.display())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                    .mt_1(),
                )
                .when(!m.cc.is_empty(), |s| {
                    s.child(caption(format!(
                        "Cc  {}",
                        m.cc.iter()
                            .map(|a| a.display())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )))
                })
                .child(div().mt_4().line_height(px(25.)).child(text))
                .child(
                    self.control(("inspect", i), Cmd::Inspect(i), cx)
                        .py_3()
                        .text_color(rgb(ORANGE))
                        .text_size(px(14.))
                        .child("Select text & view links"),
                );
            for (j, a) in m.attachments.iter().enumerate() {
                if !a.inline {
                    body = body.child(
                        self.control(("file", i * 10000 + j), Cmd::Download(i, j), cx)
                            .w_full()
                            .p_3()
                            .rounded_lg()
                            .bg(rgb(PANEL))
                            .child(format!("Save  •  {}", a.filename)),
                    );
                }
            }
            body = body.child(div().h(px(1.)).bg(rgb(LINE)));
        }
        let bottom = bar()
            .border_t_1()
            .border_color(rgb(LINE))
            .py_2()
            .child(self.button("Reply", Cmd::Compose(ComposeMode::Reply), cx))
            .child(self.button("Reply all", Cmd::Compose(ComposeMode::ReplyAll), cx))
            .child(self.button("Forward", Cmd::Compose(ComposeMode::Forward), cx));
        stack().child(top).child(body).child(bottom)
    }
    fn menu(&self, cx: &mut Cx) -> Div {
        let mut list = options();
        let title = match self.screen {
            Screen::People => {
                list = list.child(
                    self.option("Find contacts", Cmd::FindPeople, cx)
                        .text_color(rgb(ORANGE)),
                );
                if self.contacts.is_empty() {
                    list = list.child(caption("No matching contacts").p_3());
                }
                for (i, c) in self.contacts.iter().enumerate() {
                    list = list.child(
                        bar()
                            .px_0()
                            .child(
                                self.control(
                                    ("contact", i),
                                    Cmd::Folder(
                                        c.display().into(),
                                        MailboxView::Contact(c.email.clone()),
                                    ),
                                    cx,
                                )
                                .flex_1()
                                .min_w_0()
                                .py_3()
                                .child(div().truncate().child(c.display().to_string()))
                                .child(caption(c.email.clone()).truncate()),
                            )
                            .child(
                                self.control(("vip", i), Cmd::Vip(c.email.clone(), !c.vip), cx)
                                    .p_3()
                                    .text_color(rgb(if c.vip { ORANGE } else { MUTED }))
                                    .child(if c.vip { "VIP ✓" } else { "VIP" }),
                            )
                            .when(self.account().is_some(), |s| {
                                s.child(
                                    self.control(("write", i), Cmd::Write(c.email.clone()), cx)
                                        .py_3()
                                        .text_color(rgb(ORANGE))
                                        .child("Write"),
                                )
                            }),
                    );
                }
                "Contacts"
            }
            Screen::Settings => {
                list = list
                    .child(self.option("Sender name & signature", Cmd::Signature, cx))
                    .child(self.option("Android notification access", Cmd::Alerts, cx))
                    .child(self.option(
                        if self.quiet {
                            "Quiet hours  ·  22:00 – 07:00"
                        } else {
                            "Quiet hours  ·  Off"
                        },
                        Cmd::Quiet,
                        cx,
                    ))
                    .child(caption("Notify me about").py_3());
                if let Some(a) = self.accounts.iter().find(|a| self.account() == Some(a.id)) {
                    for rule in rumomail_core::notify::NotifyRule::ALL {
                        list = list.child(
                            self.option(rule.describe(), Cmd::Rule(rule), cx)
                                .when(rule == a.notify, |s| {
                                    s.font_family("Noto Serif").font_weight(FontWeight::BOLD)
                                }),
                        );
                    }
                }
                list = list.child(
                    caption(
                        "VIP mail bypasses the account rule. Quiet hours apply to all accounts.",
                    )
                    .p_2(),
                );
                "Settings"
            }
            Screen::Folders => {
                if !self.demo {
                    list = list.child(self.option("Sync now", Cmd::Sync, cx));
                    for a in self.accounts.iter().filter(|a| self.scope.includes(a.id)) {
                        let status = self.mail.live.sync_status(a.id);
                        list = list.child(
                            caption(format!(
                                "{}  ·  {}",
                                a.email,
                                status
                                    .error
                                    .unwrap_or_else(|| format!("{:?}", status.phase))
                            ))
                            .px_2(),
                        );
                    }
                }
                list = list.child(self.option(
                    format!("Drafts  ·  {}", self.drafts.len()),
                    Cmd::Go(Screen::Drafts),
                    cx,
                ));
                if !self.demo {
                    list =
                        list.child(self.option("Outbox & scheduled", Cmd::Go(Screen::Outbox), cx));
                }
                list = list.child(self.option("Contacts", Cmd::Go(Screen::People), cx));
                for (name, view) in [
                    ("Sent", MailboxView::label(SENT)),
                    ("Important", MailboxView::label(IMPORTANT)),
                    ("Unread", MailboxView::Search("is:unread".into())),
                    ("Snoozed", MailboxView::Reserved(ReservedLabel::Snoozed)),
                    ("Muted", MailboxView::Reserved(ReservedLabel::Muted)),
                    ("Spam", MailboxView::label(SPAM)),
                    ("Trash", MailboxView::label(TRASH)),
                ] {
                    list = list.child(self.option(name, Cmd::Folder(name.into(), view), cx));
                }
                if !self.demo && self.accounts.len() > 1 {
                    list = list.child(caption("Shared labels").p_2());
                    for shared in &self.shared {
                        list = list.child(self.option(
                            format!("{}  ·  {}", shared.name, shared.threads_total),
                            Cmd::Folder(shared.name.clone(), MailboxView::SharedLabel(shared.id)),
                            cx,
                        ));
                    }
                    list = list.child(self.option("+ New shared label", Cmd::NewShared, cx));
                }
                if self.account().is_some() {
                    list = list.child(caption("Labels").p_2());
                    for l in &self.labels {
                        list = list.child(self.option(
                            l.name.clone(),
                            Cmd::Folder(l.name.clone(), MailboxView::Label(l.id.clone())),
                            cx,
                        ));
                    }
                    list = list.child(self.option("+ New label", Cmd::NewLabel, cx));
                }
                list = list.child(
                    caption("Swipe left to archive or restore. Swipe right to change read status.")
                        .p_2(),
                );
                "Folders"
            }
            Screen::Accounts | Screen::From => {
                let choosing = self.screen == Screen::From;
                if !choosing && self.accounts.len() > 1 {
                    list = list.child(self.option(
                        "All accounts",
                        Cmd::Switch(false, AccountScope::All),
                        cx,
                    ));
                }
                for a in &self.accounts {
                    let active = !self.demo && self.account() == Some(a.id);
                    list = list.child(
                        self.option(
                            a.email.clone(),
                            if choosing {
                                Cmd::From(a.id)
                            } else {
                                Cmd::Switch(false, AccountScope::One(a.id))
                            },
                            cx,
                        )
                        .when(active, |s| {
                            s.font_family("Noto Serif").font_weight(FontWeight::BOLD)
                        }),
                    );
                }
                if !choosing {
                    list = list
                        .child(
                            self.option("Demo account", Cmd::Switch(true, AccountScope::All), cx)
                                .when(self.demo, |s| {
                                    s.font_family("Noto Serif").font_weight(FontWeight::BOLD)
                                }),
                        )
                        .child(
                            self.option("+ Add Gmail account", Cmd::Add, cx)
                                .text_color(rgb(ORANGE)),
                        );
                    if !self.demo && self.account().is_some() {
                        list = list.child(self.option(
                            "Account settings",
                            Cmd::Go(Screen::Settings),
                            cx,
                        ));
                        list = list.child(self.option("Remove current account", Cmd::Remove, cx));
                    }
                }
                if choosing { "Send from" } else { "Accounts" }
            }
            Screen::Drafts => {
                for (i, d) in self.drafts.iter().enumerate() {
                    list = list.child(
                        bar()
                            .px_0()
                            .child(
                                self.control(("draft", i), Cmd::Edit(i), cx)
                                    .flex_1()
                                    .min_w_0()
                                    .py_4()
                                    .child(div().truncate().child(d.title()))
                                    .child(caption(d.body.clone()).truncate()),
                            )
                            .child(
                                self.control(("discard", i), Cmd::Discard(i), cx)
                                    .py_4()
                                    .text_color(rgb(ORANGE))
                                    .child("Discard"),
                            ),
                    );
                }
                if self.drafts.is_empty() {
                    list = list.child(caption("No saved drafts").p_4());
                }
                "Drafts"
            }
            Screen::Outbox => {
                for (i, m) in self.outbox.iter().enumerate() {
                    let status =
                        m.last_error
                            .clone()
                            .unwrap_or_else(|| match m.mutation.sends_at() {
                                Some(t) if t > Timestamp::now() => format!(
                                    "Due in {} min",
                                    t.since(Timestamp::now()).as_secs().div_ceil(60)
                                ),
                                _ => "Waiting to sync".into(),
                            });
                    list = list.child(
                        div()
                            .py_3()
                            .child(
                                self.outbox_titles
                                    .get(i)
                                    .cloned()
                                    .unwrap_or_else(|| m.mutation.title()),
                            )
                            .child(caption(status))
                            .when(m.mutation.is_send(), |s| {
                                s.child(
                                    self.control(("cancel", i), Cmd::Cancel(i), cx)
                                        .py_3()
                                        .text_color(rgb(ORANGE))
                                        .child("Cancel send"),
                                )
                            }),
                    );
                }
                if self.outbox.iter().any(|m| m.is_failed()) {
                    list = list.child(self.option("Retry failed changes", Cmd::Retry, cx));
                }
                if self.outbox.is_empty() {
                    list = list.child(caption("Nothing waiting to send").p_4());
                }
                "Outbox"
            }
            Screen::More | Screen::Labels => {
                let Some(d) = &self.detail else {
                    return stack().child(self.top("Message", cx));
                };
                let r = &d.summary;
                let keys = || vec![r.key.clone()];
                if self.screen == Screen::Labels {
                    for shared in &self.shared {
                        let on = shared
                            .label_in(r.key.account_id)
                            .is_some_and(|id| r.has_label(id.as_str()));
                        let (add, remove) = if on {
                            (vec![], vec![shared.id])
                        } else {
                            (vec![shared.id], vec![])
                        };
                        list = list.child(self.option(
                            format!("{} {}  ·  Shared", if on { "✓" } else { "+" }, shared.name),
                            Cmd::Apply(MailAction::ModifySharedLabels {
                                threads: keys(),
                                add,
                                remove,
                            }),
                            cx,
                        ));
                    }
                    for l in &self.labels {
                        let id = l.id.as_str();
                        let selected = r.has_label(id);
                        let delta = if selected {
                            LabelDelta::new(&[], &[id])
                        } else {
                            LabelDelta::new(&[id], &[])
                        };
                        list = list.child(self.option(
                            format!("{} {}", if selected { "✓" } else { "+" }, l.name),
                            Cmd::Apply(MailAction::ModifyLabels {
                                threads: keys(),
                                delta,
                            }),
                            cx,
                        ));
                    }
                    list = list.child(self.option("Create label", Cmd::NewLabel, cx));
                    "Labels"
                } else {
                    list = list.child(self.option("Labels", Cmd::Go(Screen::Labels), cx));
                    for (name, action) in [
                        (
                            "Mark unread",
                            MailAction::SetRead {
                                threads: keys(),
                                read: false,
                            },
                        ),
                        (
                            if r.important {
                                "Remove importance"
                            } else {
                                "Mark important"
                            },
                            MailAction::SetImportant {
                                threads: keys(),
                                important: !r.important,
                            },
                        ),
                        (
                            if r.local.muted { "Unmute" } else { "Mute" },
                            MailAction::SetMuted {
                                threads: keys(),
                                muted: !r.local.muted,
                            },
                        ),
                        (
                            if r.has_label(SPAM) {
                                "Not spam"
                            } else {
                                "Mark spam"
                            },
                            if r.has_label(SPAM) {
                                MailAction::UnmarkSpam { threads: keys() }
                            } else {
                                MailAction::MarkSpam { threads: keys() }
                            },
                        ),
                        (
                            if r.has_label(TRASH) {
                                "Restore from Trash"
                            } else {
                                "Move to Trash"
                            },
                            if r.has_label(TRASH) {
                                MailAction::Untrash { threads: keys() }
                            } else {
                                MailAction::Trash { threads: keys() }
                            },
                        ),
                    ] {
                        list = list.child(self.option(name, Cmd::Apply(action), cx));
                    }
                    if r.local.snoozed_until.is_some() {
                        list = list.child(self.option(
                            "End snooze",
                            Cmd::Apply(MailAction::Unsnooze { threads: keys() }),
                            cx,
                        ));
                    }
                    for (name, hours) in [
                        ("Snooze for an hour", 1),
                        ("Snooze for a day", 24),
                        ("Snooze for a week", 168),
                    ] {
                        list = list.child(self.option(
                            name,
                            Cmd::Apply(MailAction::Snooze {
                                threads: keys(),
                                wake_at: Timestamp::now().plus(Duration::from_secs(hours * 3600)),
                            }),
                            cx,
                        ));
                    }
                    "Conversation"
                }
            }
            _ => "Mail",
        };
        stack().child(self.top(title, cx)).child(list)
    }

    pub(super) fn render(&mut self, window: &mut Window, cx: &mut Cx) -> Div {
        let mut root = stack()
            .bg(rgb(BG))
            .text_color(rgb(0xf6f6fa))
            .text_size(px(16.))
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_scroll(cx.listener(|root, e: &ScrollEvent, _, cx| {
                if let Some(s) = &mut root.0 {
                    s.pan(e, cx);
                }
            }))
            .on_key_down(cx.listener(|root, e: &KeyDownEvent, window, cx| {
                let Some(s) = &mut root.0 else { return };
                match e.keystroke.key.as_str() {
                    "escape"
                        if s.screen != Screen::List
                            || s.view != MailboxView::label(INBOX)
                            || s.selecting =>
                    {
                        s.back();
                        s.finish(Ok(()), cx);
                        s.focus.focus(window, cx);
                    }
                    "tab" if e.keystroke.modifiers.shift => window.focus_prev(cx),
                    "tab" => window.focus_next(cx),
                    _ => return,
                }
                cx.stop_propagation();
                window.prevent_default();
            }));
        if let Some(win) = jni::platform().and_then(|p| p.primary_window()) {
            let area = win.safe_area_insets_logical();
            // Native dialogs own the IME. Some GPUI builds retain its height
            // in the safe area after dismissal until the next configuration change.
            if area.bottom < 100. {
                self.stable_bottom = area.bottom;
            }
            root = root
                .pt(px(area.top))
                .pb(px(self.stable_bottom))
                .pl(px(area.left))
                .pr(px(area.right));
        }
        let mut page = match (&self.screen, &self.detail) {
            (Screen::List, _) => self.list(cx),
            (Screen::Reader, Some(d)) => self.reader(d, cx),
            _ => self.menu(cx),
        };
        if self.motion {
            if let Some((start, x, y)) = self.transition {
                let t = (start.elapsed().as_secs_f32() / 0.255).min(1.);
                if t < 1. {
                    let remaining = (1. - t).powi(4);
                    page = page
                        .relative()
                        .left(px(x * remaining))
                        .top(px(y * remaining))
                        .opacity(1. - 0.55 * remaining);
                    window.request_animation_frame();
                } else {
                    self.transition = None;
                }
            }
            if self
                .settling
                .as_ref()
                .is_some_and(|(_, _, t)| t.elapsed().as_millis() < 240)
            {
                window.request_animation_frame();
            } else {
                self.settling = None;
            }
        }
        let mut stage = div().relative().flex_1().min_h_0().overflow_hidden();
        if let Some(dx) = self.back_drag {
            stage = stage.child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .pl_4()
                    .bg(rgb(PANEL))
                    .text_color(rgb(ORANGE))
                    .child(if dx >= 105. { "‹ Back" } else { "‹" }),
            );
            page = page.relative().left(px(dx)).bg(rgb(BG)).shadow_lg();
        }
        let mut pull = self.pull.unwrap_or(0.);
        if let Some((start, dy)) = self.restoring {
            let t = (start.elapsed().as_secs_f32() / 0.26).min(1.);
            if self.motion && t < 1. {
                pull = dy * (1. - t).powi(3);
                window.request_animation_frame();
            } else {
                self.restoring = None;
            }
        }
        if pull > 0. {
            stage = stage.child(
                div()
                    .absolute()
                    .w_full()
                    .h(px(pull))
                    .flex()
                    .justify_center()
                    .items_center()
                    .text_color(rgb(ORANGE))
                    .child(if pull >= 54. {
                        "Release to sync"
                    } else {
                        "Pull to sync"
                    }),
            );
            page = page.relative().top(px(pull)).bg(rgb(BG));
        }
        root = root.child(stage.child(page));
        if let Some(label) = self.busy {
            root = root.child(caption(label).px_5().py_2().bg(rgb(PANEL)));
        }
        if let Some((text, start)) = &self.toast {
            let t = if self.motion {
                (start.elapsed().as_secs_f32() / 0.22).min(1.)
            } else {
                1.
            };
            if t < 1. {
                window.request_animation_frame();
            }
            root = root.child(
                bar()
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(self.stable_bottom + 76. - 24. * (1. - t).powi(3)))
                    .rounded_xl()
                    .shadow_lg()
                    .opacity(t)
                    .occlude()
                    .bg(rgb(PANEL))
                    .px_4()
                    .min_h(px(48.))
                    .child(div().flex_1().text_size(px(14.)).child(text.clone()))
                    .when(self.undo.is_some(), |s| {
                        s.child(self.button("Undo", Cmd::Undo, cx))
                    }),
            );
        }
        root
    }
}
