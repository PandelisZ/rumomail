use rumomail_core::{
    account::{AppPassword, ConnectionRequest, MailProvider, ServerSettings},
    config::{AppConfig, Paths},
    mcp::SecretStore,
    model::system_labels::*,
    mutation::MailAction,
    service::MailService,
    store::{MailStore, RemoteBatch},
    *,
};
use rumomail_gmail::{GmailService, MemoryTokenStore};
use rumomail_imap::ImapProvider;
use rumomail_store::{SqliteStore, testkit::message};
use std::{path::Path, sync::Arc};

pub struct Mailbox {
    pub live: Arc<GmailService>,
    pub demo: Arc<GmailService>,
    pub demo_id: AccountId,
}

impl Mailbox {
    pub fn open(dir: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        let config = AppConfig::load_from(Paths::at(dir), |_| None)?;
        let provider = ImapProvider::new(secrets, config.sync.clone());
        Self::with_provider(config, provider)
    }

    fn with_provider(config: AppConfig, provider: ImapProvider) -> Result<Self> {
        let live_store = SqliteStore::open(config.paths.database_file())?;
        let demo_store = SqliteStore::open(config.paths.data_dir.join("preview.db"))?;
        // Only our picker creates these private copies. Once a draft has
        // been sent or discarded its file can be reclaimed on cold start.
        let mut retained = std::collections::HashSet::new();
        for store in [&live_store, &demo_store] {
            for d in store.list_drafts(query::AccountScope::All)? {
                retained.extend(
                    d.attachments
                        .into_iter()
                        .filter_map(|a| a.path.file_name().map(|n| n.to_owned())),
                );
            }
        }
        if let Ok(files) = std::fs::read_dir(&config.paths.data_dir) {
            for entry in files.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("attachment-")
                    && name.ends_with(".bin")
                    && !retained.contains(&entry.file_name())
                {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        let demo_id = match demo_store.find_account_by_email("me@example.com")? {
            Some(a) => a.id,
            None => {
                demo_store
                    .insert_account(&NewAccount::gmail_api("me@example.com", "Demo"))?
                    .id
            }
        };
        // Only the live service is started. No demo mutation can reach the network.
        if demo_store
            .get_thread(&ThreadKey::new(demo_id, ThreadId::new("preview-0")))?
            .is_none()
        {
            seed(&demo_store, demo_id)?;
        }
        let demo = GmailService::new(
            Arc::new(demo_store),
            AppConfig {
                paths: config.paths.demo(),
                ..Default::default()
            },
            Arc::new(MemoryTokenStore::new()),
        );
        let live = GmailService::new(
            Arc::new(live_store),
            config,
            Arc::new(MemoryTokenStore::new()),
        )
        .with_provider(Arc::new(provider));
        live.start()?;
        Ok(Self {
            live: Arc::new(live),
            demo: Arc::new(demo),
            demo_id,
        })
    }

    pub fn wake_demo(&self) -> Result<()> {
        let store = self.demo.store();
        let threads = store
            .due_snoozes(self.demo_id, Timestamp::now(), 100)?
            .into_iter()
            .map(|s| s.key)
            .collect::<Vec<_>>();
        if !threads.is_empty() {
            self.demo.apply(&MailAction::Unsnooze { threads })?;
        }
        Ok(())
    }
}

impl Drop for Mailbox {
    fn drop(&mut self) {
        self.live.shutdown();
    }
}

pub fn gmail_request(email: &str, password: &str) -> Result<ConnectionRequest> {
    let settings = ServerSettings::gmail(email);
    let request = ConnectionRequest {
        email: settings.username.clone(),
        settings,
        display_name: String::new(),
        password: Some(AppPassword::from_user_input(password, MailProvider::Gmail)?),
    };
    request.validate()?;
    Ok(request)
}

pub fn connect(service: &GmailService, request: &ConnectionRequest) -> Result<Account> {
    let outcome = service.connect_account(1, request, &CancelToken::new())?;
    if let Some(failure) = outcome.report.failure {
        return Err(failure.into_error(request.settings.provider));
    }
    outcome
        .account
        .ok_or_else(|| Error::Invalid("Account could not be added.".into()))
}

pub fn addresses(text: &str) -> Result<Vec<Address>> {
    let (addresses, invalid) = Address::parse_list(text);
    if !invalid.is_empty() || (!text.trim().is_empty() && addresses.is_empty()) {
        return Err(Error::Invalid("Check the recipient addresses.".into()));
    }
    Ok(addresses)
}
fn seed(store: &SqliteStore, account: AccountId) -> Result<()> {
    let samples = [
        (
            "Maya Chen",
            "Friday at the studio",
            "Can you bring the contact sheets?\n\nThe studio is ours from ten until two on Friday. I'll bring the prints from Monday and a few frames so we can try out the wall layout.\n\nSee you there,\nMaya",
        ),
        (
            "Theo Grant",
            "A weekend in Brighton",
            "I found a little flat near the pier. There's room for all four of us and we can walk there from the station. Shall I book it?",
        ),
        (
            "Field Notes",
            "Walking the coast path",
            "This month we head west from Lyme Regis. Pack a flask, take the early bus and look for the steps down to the beach just beyond the harbour.",
        ),
        (
            "Nina Patel",
            "Book club on Thursday",
            "We're meeting upstairs at the Rose at seven. Bring a suggestion for next month, even if you haven't finished this one.",
        ),
        (
            "Parcel Post",
            "Your order is on its way",
            "Your parcel left the depot this morning. We'll leave it with reception if you're out.",
        ),
        (
            "Sam Rivera",
            "Kitchen shelves",
            "The oak samples arrived. I think the pale one will look good next to the tiles. Can I drop them off tomorrow?",
        ),
        (
            "Atlas Cinema",
            "Two tickets confirmed",
            "Screen 2, seats F8 and F9. Doors open at 18:30. Please arrive before the programme starts.",
        ),
        (
            "Ana Silva",
            "Sunday lunch",
            "Come by around one. I'm making fresh pasta and there's plenty of room if you want to bring a friend.",
        ),
        (
            "Tom Bell",
            "Cycle route",
            "Let's meet by the canal bridge. The towpath is open again all the way to the park.",
        ),
    ];
    let now = rumomail_core::time::Timestamp::now().as_millis();
    let messages = samples
        .into_iter()
        .enumerate()
        .map(|(i, (name, subject, body))| {
            let id = format!("preview-{i}");
            let mut labels = vec![INBOX];
            if i < 3 {
                labels.push(UNREAD);
            }
            if i == 1 {
                labels.push(STARRED);
            }
            let mut mail = message(
                account,
                &id,
                &id,
                &format!("{name} <sender{i}@example.com>"),
                subject,
                now - [8, 32, 75, 130, 187, 292, 330, 480, 690][i] * 60_000,
                &labels,
            );
            mail.message.snippet = body.replace('\n', " ");
            mail.body = Some(MessageBody {
                plain: Some(body.into()),
                html: None,
            });
            mail
        })
        .collect();
    store.apply_remote_batch(
        account,
        &RemoteBatch {
            messages,
            ..Default::default()
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rumomail_core::{
        mcp::MemorySecretStore,
        query::{AccountScope, MailboxView, PageRequest, ThreadQuery},
    };
    use rumomail_imap::mock::MockServer;

    fn rows(service: &GmailService, view: MailboxView) -> Result<Vec<ThreadSummary>> {
        Ok(service
            .store()
            .list_threads(
                &ThreadQuery::new(AccountScope::All, view),
                &PageRequest::top(50),
            )?
            .threads)
    }

    #[test]
    fn isolated_demo_and_persistent_actions() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let open = || Mailbox::open(dir.path(), Arc::new(MemorySecretStore::new()));
        let m = open()?;
        let inbox = || MailboxView::label(INBOX);
        let original = rows(&m.demo, inbox())?;
        let threads = vec![original[0].key.clone()];
        assert!(rows(&m.live, inbox())?.is_empty());
        m.demo.apply(&MailAction::SetRead {
            threads: threads.clone(),
            read: true,
        })?;
        m.demo.apply(&MailAction::SetStarred {
            threads: threads.clone(),
            starred: true,
        })?;
        let receipt = m.demo.apply(&MailAction::Archive { threads })?;
        drop(m);
        let m = open()?;
        assert_eq!(rows(&m.demo, inbox())?.len(), original.len() - 1);
        let found = rows(&m.demo, MailboxView::Search("studio".into()))?;
        assert!(found[0].starred && !found[0].unread);
        m.demo.undo(&receipt)?;
        assert_eq!(rows(&m.demo, inbox())?.len(), original.len());
        m.wake_demo()?;
        Ok(())
    }

    #[test]
    fn snooze_labels_and_reply_draft() -> Result<()> {
        use rumomail_core::{backend::LabelSpec, labels::ReservedLabel, mutation::LabelDelta};
        let dir = tempfile::tempdir().unwrap();
        let m = Mailbox::open(dir.path(), Arc::new(MemorySecretStore::new()))?;
        let svc = &m.demo;
        let row = rows(svc, MailboxView::label(INBOX))?.remove(0);
        let threads = vec![row.key.clone()];
        let label = svc.create_label(
            m.demo_id,
            &LabelSpec {
                name: "Studio".into(),
                show_in_sidebar: true,
                color: None,
            },
        )?;
        svc.apply(&MailAction::ModifyLabels {
            threads: threads.clone(),
            delta: LabelDelta::new(&[label.id.as_str()], &[]),
        })?;
        assert_eq!(rows(svc, MailboxView::Label(label.id))?.len(), 1);
        let undo = svc.apply(&MailAction::Snooze {
            threads,
            wake_at: Timestamp::now().plus(std::time::Duration::from_secs(3600)),
        })?;
        assert_eq!(
            rows(svc, MailboxView::Reserved(ReservedLabel::Snoozed))?.len(),
            1
        );
        svc.undo(&undo)?;
        assert_eq!(rows(svc, MailboxView::label(INBOX))?[0].key, row.key);
        let d = svc.store().get_thread(&row.key)?.unwrap();
        let mut draft = svc.new_reply(&row.key, &d.messages[0].message.id, ComposeMode::Reply)?;
        assert_eq!(draft.to[0].email, d.messages[0].message.from.email);
        assert!(draft.quoted.is_some());
        draft.set_rich(richtext::RichText {
            blocks: vec![BodyBlock::Paragraph {
                spans: vec![TextSpan {
                    bold: true,
                    ..TextSpan::plain("Friday")
                }],
            }],
        });
        svc.save_draft(&draft)?;
        assert!(
            svc.store()
                .get_draft(m.demo_id, &draft.id)?
                .unwrap()
                .rich
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn sync_and_send_over_local_tls() -> Result<()> {
        let server = MockServer::gmail();
        server.seed(3, 42);
        let dir = tempfile::tempdir().unwrap();
        let mut config = AppConfig::load_from(Paths::at(dir.path()), |_| None)?;
        config.sync.undo_send_secs = 0;
        let provider = ImapProvider::new(Arc::new(MemorySecretStore::new()), config.sync.clone())
            .with_trust_roots(server.trust());
        let m = Mailbox::with_provider(config, provider)?;
        let account = connect(&m.live, &server.request())?;
        m.live.sync_blocking(account.id)?;
        let list = rows(&m.live, MailboxView::label(ALL_MAIL))?;
        assert!(!list.is_empty());
        let detail = m.live.load_thread(&list[0].key)?;
        assert!(detail.messages[0].body.is_some());
        let mut draft = m.live.new_draft(account.id)?;
        draft.to = addresses("reader@example.org")?;
        draft.subject = "Android integration".into();
        draft.body = "Message to the local test server".into();
        m.live.save_draft(&draft)?;
        let scheduled = m.live.schedule_send(
            &draft,
            Timestamp::now().plus(std::time::Duration::from_secs(3600)),
        )?;
        assert_eq!(m.live.list_scheduled(AccountScope::All)?.len(), 1);
        assert!(m.live.undo_send(&scheduled)?);
        assert!(m.live.list_scheduled(AccountScope::All)?.is_empty());
        assert!(server.sent().is_empty());
        m.live.send_draft(&draft)?;
        m.live.flush_outbox_blocking(account.id)?;
        assert_eq!(server.sent().len(), 1);
        assert!(gmail_request("", "").is_err());
        Ok(())
    }
}
