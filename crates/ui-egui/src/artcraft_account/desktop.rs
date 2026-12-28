//! The desktop's ArtCraft account: the Preferences page over the shared screens ([`craft::artcraft_ui`]) and the account
//! service ([`craft::artcraft_account`]).
//!
//! Every call to the service, the shared list of accounts and the password storage runs on a thread of its own and
//! reports back to [`tick`]. Each job has a number, and news of a job that was given up is dropped, except a session
//! that could not be ended: the person is always told about that one.
//!
//! The approval link is a secret. The host opens it without the status bar or the log naming it, and Copy Link is the
//! only other place it goes to. The clipboard is cleared of it when the request ends.

use std::cell::{Cell, OnceCell};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use craft::artcraft_account::generate::Folders;
use craft::artcraft_account::{
    Account as Person, AccountConfig, ArtCraftAccount, CancelToken, EndReason, Error, ErrorKind, SaveFailed, SavedSignIn, Secret, Session,
    SessionCheck, SignInStore, StillOpen, SuiteStore, WaitState, WebPage as Address,
};
use craft::artcraft_ui::{
    Account, AccountAction, AccountName, AccountNotices, AccountPage, Approval, ArtCraftWords, Balance, IdentityDialog, Installation, LastBalance,
    PermissionRow, SignInDialog, SignInProblem, SignInRequest, SignInStage, SignOutDialog, SignOutRequest, SignedIn, SignedOut, UserCode,
    WaitTrouble, WebPage,
};
use craft::i18n::{DateTime, TimeZone};
use craft::suite_account::{Keychain, Store, TokenStore};
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::dialog::{DialogHost, DialogId, DialogResult, PromptChoice, StandardPrompt};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::runtime::env::Env;
use egui::{Context, Ui};
use sha2::{Digest as _, Sha256};

use super::{DESKTOP_APP, USE_ARTCRAFT};
use crate::ai_enlarge::Access;
use crate::{VectorcraftApp, prefs_dialog};

mod library;

pub(crate) use library::{
    Reach, comes_by_automation as library_comes_by_automation, context_replaced as library_context_replaced, led_by, opened_by_person, panels_begin,
    panels_drawn, reach as library_reach, relays, show as show_library,
};

/// The least time between two readings of the balance that the person did not ask for.
const READ_AGAIN_SECS: f64 = 10.0;

/// How many frames try to clear a clipboard that refuses.
const CLEAR_TRIES: u32 = 60;

/// The longest wait for the next of those frames.
const CLEAR_AGAIN: Duration = Duration::from_millis(100);

/// What the approval page in the browser calls the app.
const PAGE_NAME: &str = "ArtCraft Desktop";

/// The ArtCraft account on the shared list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedAccount {
    pub id: String,
    pub name: String,
    /// Another number for each sign-in, also of the same account.
    pub sign_in: u32,
}

/// Whether `a` and `b` are the same sign-in, or neither is one. The list can leave a name out for a while.
fn same_sign_in(a: Option<&ListedAccount>, b: Option<&ListedAccount>) -> bool {
    let key = |listed: &ListedAccount| (listed.id.clone(), listed.sign_in);
    a.map(key) == b.map(key)
}

/// The sign-in every Craft app on this computer shares.
pub trait SharedSignIn: SignInStore + Send + Sync {
    /// Whether this computer can keep a sign-in.
    fn usable(&self) -> Result<(), Error>;

    /// The ArtCraft account on the shared list. Reads no session, so the password storage asks for nothing. An error when
    /// the list can't be read, which says nothing about who is signed in.
    fn listed(&self) -> Result<Option<ListedAccount>, Error>;
}

/// [`SharedSignIn`] over the suite's account store.
pub struct SharedStore<S: TokenStore = Keychain> {
    sign_in: SuiteStore<S>,
    list: Store<S>,
}

impl SharedStore<Keychain> {
    /// The account list in `folder` and this computer's password storage. `None` keeps nothing.
    pub fn at(folder: Option<PathBuf>) -> Self {
        Self::new(Store::at(folder.clone(), Keychain), Store::at(folder, Keychain))
    }
}

impl<S: TokenStore> SharedStore<S> {
    /// Both stores are of one folder and one token store.
    pub fn new(sign_in: Store<S>, list: Store<S>) -> Self {
        Self { sign_in: SuiteStore::new(sign_in), list }
    }
}

impl<S: TokenStore> SignInStore for SharedStore<S> {
    fn get(&self) -> Result<Option<SavedSignIn>, Error> {
        self.sign_in.get()
    }

    fn set(&self, saved: &SavedSignIn) -> Result<(), Error> {
        self.sign_in.set(saved)
    }

    fn delete(&self) -> Result<(), Error> {
        self.sign_in.delete()
    }

    fn exclusive(&self, work: &mut dyn FnMut()) -> Result<(), Error> {
        self.sign_in.exclusive(work)
    }
}

impl<S: TokenStore + Send + Sync> SharedSignIn for SharedStore<S> {
    fn usable(&self) -> Result<(), Error> {
        self.sign_in.usable()
    }

    fn listed(&self) -> Result<Option<ListedAccount>, Error> {
        // The list names each account's service by its address, which is the default service's here.
        let service = AccountConfig::default().base;
        let list = self.list.accounts().map_err(|_| Error::new(ErrorKind::Storage, "the account list could not be read"))?;
        let listed = list.current_for_service(&service);
        Ok(listed.map(|account| ListedAccount { id: account.user.clone(), name: account.display.clone(), sign_in: account.generation }))
    }
}

/// The shared sign-in with a known first reading, for a call that reads the store by itself.
struct FirstRead<'a> {
    store: &'a dyn SignInStore,
    /// What the first reading gives in place of the store's answer.
    given: Cell<Option<SavedSignIn>>,
    /// What the store answered first.
    seen: OnceCell<Option<SavedSignIn>>,
}

impl<'a> FirstRead<'a> {
    /// The first reading gives `saved`, so the call acts on that sign-in and on no other the store holds by then.
    fn giving(store: &'a dyn SignInStore, saved: SavedSignIn) -> Self {
        Self { store, given: Cell::new(Some(saved)), seen: OnceCell::new() }
    }

    /// Keeps what the store answers first.
    fn watching(store: &'a dyn SignInStore) -> Self {
        Self { store, given: Cell::new(None), seen: OnceCell::new() }
    }

    /// The session the store answered first.
    fn session(self) -> Option<Secret> {
        self.seen.into_inner().flatten().map(|saved| saved.session)
    }
}

impl SignInStore for FirstRead<'_> {
    fn get(&self) -> Result<Option<SavedSignIn>, Error> {
        if let Some(saved) = self.given.take() {
            return Ok(Some(saved));
        }
        let saved = self.store.get()?;
        self.seen.get_or_init(|| saved.clone());
        Ok(saved)
    }

    fn set(&self, saved: &SavedSignIn) -> Result<(), Error> {
        self.store.set(saved)
    }

    fn delete(&self) -> Result<(), Error> {
        self.store.delete()
    }

    fn exclusive(&self, work: &mut dyn FnMut()) -> Result<(), Error> {
        self.store.exclusive(work)
    }
}

/// Opens an address in the browser from any thread, and says whether it opened. It must not log or show the address.
pub type OpenPage = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// What the host gives the page ([`Services::artcraft`](crate::Services::artcraft)).
#[derive(Clone)]
pub struct ArtCraftHost {
    /// The account service.
    pub account: ArtCraftAccount,
    /// Where the sign-in is kept.
    pub store: Arc<dyn SharedSignIn>,
    /// Opens the approval page.
    pub open_page: OpenPage,
    /// Which apps share the sign-in.
    pub installation: Installation,
    /// Where generated pictures and their records are kept. Without it no picture can be made.
    pub folders: Option<Folders>,
}

/// The sign-in the last reading loaded, which the Generate Image panel makes pictures with.
#[derive(Clone)]
pub(crate) struct Login {
    /// The account as the store names it.
    pub(crate) person: Person,
    /// Tells this session from a newer one of the same account.
    pub(crate) secret: Secret,
    pub(crate) session: Session,
}

/// An account as the shared list names it.
#[derive(Clone)]
struct Who {
    id: String,
    name: AccountName,
}

impl Who {
    /// `None` when neither the name nor the identifier can be shown.
    fn new(id: String, name: &str) -> Option<Self> {
        let name = AccountName::new(name).or_else(|| AccountName::new(&id))?;
        Some(Self { id, name })
    }

    /// Tells this account from another in the settings file without naming it there.
    fn mark(&self) -> String {
        Sha256::digest(self.id.as_bytes()).iter().take(8).map(|byte| format!("{byte:02x}")).collect()
    }
}

/// What a reading of the sign-in and its balance found.
enum Found {
    Nobody(SignedOut),
    /// The shared list could not be read, so it is not known who is signed in.
    Unread,
    Locked(Who),
    /// Signed in, with the credits, or `None` when they could not be read.
    Here(Who, Option<u64>),
}

/// What a job reports.
enum News {
    /// A reading found this account on the list, or none.
    ListHas(Option<ListedAccount>),
    /// A reading found this account on the list; its balance follows.
    Listed(Who),
    /// A reading found this session in the store.
    Held(Secret),
    /// The session a reading found can be used: the way to the account's pictures and folders. Comes before
    /// [`News::Ready`], which is dropped when the service refused this session before.
    Opened(library::Opened),
    /// The session a reading found can be used.
    Ready(Login),
    Read(Found),
    /// The request was made: its code and the time it has, and the link to approve it at.
    Waiting(Approval, Secret),
    /// Whether the browser opened the approval page.
    Browser(bool),
    /// Whether the connection is lost while waiting.
    Interrupted(bool),
    Stopped(SignInProblem),
    /// Approved in the browser as this account, and not saved yet.
    Approved(AccountName),
    /// Signed in as this account, in place of the session the store held, if any. That one was ended, or comes as
    /// [`News::LeftOpen`].
    Saved(Who, Option<Secret>),
    NotSaved,
    /// The session saved before, which the store may have lost while it could not save the new one. The person may still
    /// be signed in with it, which the reading after [`News::NotSaved`] tells.
    Displaced(Displaced),
    /// A session that ArtCraft still accepts, and what the dialog says of it.
    LeftOpen(SignInProblem, StillOpen),
    /// An answer that may have held a session was lost for good, so nothing here can end that session.
    MaybeOpen,
    /// Every session that was left open was tried; the ones still open came as [`News::LeftOpen`].
    TriedAll,
    SignedOut,
    /// The person signed out and asked to remove the descriptions, and some are still on this computer.
    DescriptionsLeft,
    /// The store holds another sign-in than the one the person asked to sign out, so nothing was signed out.
    Replaced,
    /// The sign-out did not finish; whether that is because ArtCraft could not be told.
    NotSignedOut {
        unreachable: bool,
        /// The sign-in it was tried on, once the store could be read. Trying again is about this one.
        tried: Option<SavedSignIn>,
    },
    /// A job of the ArtCraft Library panel has its answer.
    Library(library::Answer),
    /// The job ended. Always its last news, also after a panic.
    Over,
}

/// A session the store held before a save that failed, and may have lost.
struct Displaced {
    session: Option<Secret>,
    open: StillOpen,
}

impl Displaced {
    /// Whether the store still holds the session, when it now holds `held`. The same account can have a newer session
    /// there by now, from another Craft app. A session that is not known is taken to be in use.
    fn is_saved(&self, held: Option<&Secret>) -> bool {
        held.is_some_and(|held| self.session.as_ref().is_none_or(|session| session == held))
    }
}

struct Update {
    job: u64,
    news: News,
}

/// Sends a job's news to the interface thread.
#[derive(Clone)]
struct Reporter {
    job: u64,
    updates: Sender<Update>,
    ctx: Context,
}

impl Reporter {
    fn send(&self, news: News) {
        // Without a receiver the app is gone, and nobody is left to tell.
        let _ = self.updates.send(Update { job: self.job, news });
        self.ctx.request_repaint();
    }
}

/// A job's reporter, which says that the job is over when the job's thread lets go of it.
struct Job(Reporter);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.send(News::Over);
    }
}

/// A reading that runs. Dropping it gives it up: it then reads and asks for nothing more.
struct Reading {
    job: u64,
    cancel: CancelToken,
    /// The person asked for it.
    asked: bool,
    /// It came with [`News::Opened`]: the library uses the session it read.
    opened: bool,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// A sign-in, from the press of Sign In until it is saved, stopped or given up. Dropping it gives it up: the request is
/// forgotten, and a session that arrives anyway is ended.
struct SignIn {
    job: u64,
    cancel: CancelToken,
    /// Tells the job whether the person confirmed the account. Dropping it is a no.
    answer: Option<Sender<bool>>,
    /// The approval link, while the request waits.
    link: Option<Secret>,
    /// The dialog it stands in. `None` while the confirmed sign-in is being saved.
    dialog: Option<DialogId>,
    /// The account the browser approved it as.
    name: Option<AccountName>,
    no_browser: bool,
    interrupted: bool,
    /// The dialog says why it stopped.
    stopped: bool,
}

impl Drop for SignIn {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The dialog that says a session is still open, and the job that tries to end it.
struct Ending {
    dialog: DialogId,
    job: Option<u64>,
    /// The sessions the job has not come to yet. They are here, too, when its thread did not start.
    left: LeftOpen,
    /// The job came to its end, so what it did not report as still open is ended.
    done: bool,
}

/// Sessions ArtCraft still accepts, with what the dialog says of each, for the job that ends them.
type LeftOpen = Arc<Mutex<Vec<(SignInProblem, StillOpen)>>>;

/// What the job has left in `left`. A job that panicked does so outside the lock.
fn next_left(left: &LeftOpen) -> Option<(SignInProblem, StillOpen)> {
    left.lock().unwrap_or_else(PoisonError::into_inner).pop()
}

/// The Sign Out dialog and the job that signs out.
struct SigningOut {
    dialog: DialogId,
    job: Option<u64>,
    /// The account the page showed when the dialog opened.
    shown: Option<String>,
    /// The account on the shared list then.
    on_list: Option<ListedAccount>,
    /// The sign-in a try before this one was about.
    tried: Option<SavedSignIn>,
    /// The person asked the job to remove the descriptions, too.
    forget: bool,
}

/// A place that shows the account: the Preferences page, the Generate Image panel or the ArtCraft Library panel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Page,
    Panel,
    Library,
}

/// When a place was last drawn.
#[derive(Default)]
struct Seen {
    /// The pass it was drawn in, and whether its window had the focus.
    drawn: Option<u64>,
    focused: bool,
}

/// The window's account state.
pub struct Runtime {
    /// `None` until the first reading.
    pub(crate) account: Option<Account>,
    /// The identifier of the account in `account`, or of the last one there.
    shown: Option<String>,
    /// The sign-in of the account, once a reading has loaded it.
    pub(crate) login: Option<Login>,
    /// What the person asked for in the Generate Image panel that the Preferences page does.
    wanted: Option<AccountAction>,
    /// What was said about the account, in the page and in the panel.
    pub(crate) notices: AccountNotices,
    updates: (Sender<Update>, Receiver<Update>),
    last_job: u64,
    /// Sign-ins and sign-outs whose threads still run, given up or not: quitting waits for them a moment.
    finishing: BTreeSet<u64>,
    read: Option<Reading>,
    /// When the last reading started, on the frame clock.
    read_at: Option<f64>,
    /// A picture was charged, and no reading started since.
    charged: bool,
    /// The last balance read, of which account, and when.
    last: Option<(String, u64, DateTime)>,
    /// General errors in a row while reading the balance.
    failures: u32,
    page: Seen,
    panel: Seen,
    /// The account another Craft app signed in to, while the page says so.
    from_other_app: Option<String>,
    /// The question whether to use another account while a picture is being made.
    switching: Option<DialogId>,
    /// Whether the shared list had an account when another part of the window first asked ([`signed_out`]).
    listed: Option<bool>,
    /// The account on the shared list when `account` was read.
    on_list: Option<ListedAccount>,
    /// The window got the focus while a reading or a sign-in ran: the shared list is looked at once that is over.
    look_at_list: bool,
    sign_in: Option<SignIn>,
    /// The person pressed Sign In elsewhere in the window: the page starts the sign-in when it is next drawn.
    sign_in_asked: bool,
    sign_out: Option<SigningOut>,
    /// Sessions ArtCraft still accepts, and whether the person was told since the last one came.
    left_open: Vec<(SignInProblem, StillOpen)>,
    left_open_told: bool,
    /// Sessions the store may have lost ([`News::Displaced`]).
    displaced: Vec<Displaced>,
    /// The shared list could not be read, and no account is known from before.
    pub(crate) unread: bool,
    ending: Option<Ending>,
    /// The approval link Copy Link put on the clipboard.
    copied: Option<Secret>,
    /// Frames in a row in which the clipboard refused to be cleared of it.
    clear_tries: u32,
    /// The viewport Preferences drew in last.
    viewport: Option<egui::ViewportId>,
    /// The ArtCraft Library panel.
    library: library::Shelf,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            account: None,
            shown: None,
            login: None,
            wanted: None,
            notices: AccountNotices::default(),
            updates: channel(),
            last_job: 0,
            finishing: BTreeSet::new(),
            read: None,
            read_at: None,
            charged: false,
            last: None,
            failures: 0,
            page: Seen::default(),
            panel: Seen::default(),
            from_other_app: None,
            switching: None,
            listed: None,
            on_list: None,
            look_at_list: false,
            sign_in: None,
            sign_in_asked: false,
            sign_out: None,
            left_open: Vec::new(),
            left_open_told: true,
            displaced: Vec::new(),
            unread: false,
            ending: None,
            copied: None,
            clear_tries: 0,
            viewport: None,
            library: library::Shelf::default(),
        }
    }
}

impl Runtime {
    fn reporter(&self, job: u64, ctx: &Context) -> Reporter {
        Reporter { job, updates: self.updates.0.clone(), ctx: ctx.clone() }
    }

    /// Runs `work` on a thread of its own and gives its number.
    fn start(&mut self, ctx: &Context, work: impl FnOnce(&Reporter) + Send + 'static) -> u64 {
        self.last_job += 1;
        let job = Job(self.reporter(self.last_job, ctx));
        let run = move || {
            let job = job;
            work(&job.0);
        };
        // A thread that can't start drops its work, and dropping it reports the job over.
        let _ = std::thread::Builder::new().name("artcraft-account".to_owned()).spawn(run);
        self.last_job
    }

    /// Whether the balance was read after the last charge, with no reading under way.
    pub(crate) fn balance_is_current(&self) -> bool {
        self.read.is_none() && !self.charged
    }

    /// Whether nobody, or an account other than `id`, is signed in. False before the first reading.
    pub(crate) fn is_not(&self, id: &str) -> bool {
        match (&self.login, &self.account) {
            // A reading loads the sign-in before the page shows its account.
            (Some(login), _) => login.person.id != id,
            (None, None) => false,
            (None, Some(Account::SignedOut(_))) => true,
            // While a confirmed sign-in is being saved, `shown` is still the account before it.
            (None, Some(_)) => self.sign_in.as_ref().is_some_and(|sign_in| sign_in.dialog.is_none()) || self.shown.as_deref() != Some(id),
        }
    }

    /// Whether the page and the panel show the account `id`.
    pub(crate) fn shows(&self, id: &str) -> bool {
        matches!(self.account, Some(Account::SignedIn(_) | Account::Locked(_))) && self.shown.as_deref() == Some(id) && !self.is_not(id)
    }

    /// The running sign-in, when `job` is its number.
    fn sign_in_of(&mut self, job: u64) -> Option<&mut SignIn> {
        self.sign_in.as_mut().filter(|sign_in| sign_in.job == job)
    }

    /// `credits` as the page shows them, read now for the account `id`; without them, the last ones of the same account.
    fn balance(&mut self, id: &str, credits: Option<u64>) -> Balance {
        let now = DateTime::from_system(SystemTime::now(), TimeZone::Local);
        match credits {
            Some(credits) => {
                self.last = Some((id.to_owned(), credits, now));
                Balance::Known(credits)
            }
            None => {
                let last = self.last.as_ref().filter(|(of, ..)| of == id);
                Balance::Unknown(last.map(|&(_, credits, at)| LastBalance::new(credits, at, now.date)))
            }
        }
    }
}

/// Whether the person at the keyboard is acting, and not a script, a control request or injected input.
pub(crate) fn by_person(app: &VectorcraftApp) -> bool {
    !app.automation_is_acting() && vectorcraft_engine::file_access::current().is_none()
}

/// The host, while the person has ArtCraft on.
pub(crate) fn host(app: &VectorcraftApp) -> Option<ArtCraftHost> {
    app.services.artcraft.clone().filter(|_| app.ui.artcraft.on)
}

/// Whether this app uses ArtCraft for the person: it has a sign-in, and Use ArtCraft in This App is on.
pub(crate) fn in_use(app: &VectorcraftApp) -> bool {
    app.services.artcraft.is_some() && app.ui.artcraft.on
}

/// Who is signed in when it is asked: as the account was read, until the shared list has another one, a new sign-in of the
/// same one, or none. An account that was not read yet is as the list has it, and one whose password storage is locked
/// counts as signed out. A list that can't be read changes nothing.
pub(crate) fn access(app: &VectorcraftApp) -> Access {
    let Some(host) = host(app) else { return Access::SignedOut };
    let runtime = &app.artcraft_account;
    let read = match &runtime.account {
        Some(Account::Locked(_)) => return Access::SignedOut,
        account => account.as_ref().map(|account| matches!(account, Account::SignedIn(_))),
    };
    let on_list = runtime.on_list.clone();
    Access::Ask(Arc::new(move || match (host.store.listed(), read) {
        (Err(_), read) => read.unwrap_or(false),
        (Ok(listed), Some(signed_in)) if same_sign_in(listed.as_ref(), on_list.as_ref()) => signed_in,
        (Ok(listed), _) => listed.is_some(),
    }))
}

/// Whether nobody is signed in, for a part of the window that shows it. Before the page has read the account, the
/// shared list of accounts says it. The list is read once, and again after the window got the focus ([`tick`]). One that
/// can't be read counts as nobody. That sends nothing, and the password storage asks for nothing.
pub(crate) fn signed_out(app: &mut VectorcraftApp) -> bool {
    if let Some(account) = &app.artcraft_account.account {
        return !matches!(account, Account::SignedIn(_));
    }
    let Some(host) = host(app) else { return true };
    !*app.artcraft_account.listed.get_or_insert_with(|| matches!(host.store.listed(), Ok(Some(_))))
}

/// The person pressed Sign In somewhere else in the window: opens the page and starts the sign-in there. Automation
/// starts none.
pub(crate) fn ask_sign_in(app: &mut VectorcraftApp) {
    if host(app).is_some() && by_person(app) {
        prefs_dialog::open(app, Some(super::PAGE));
        app.artcraft_account.sign_in_asked = true;
    }
}

/// Remembers which account this app knows, so the next one another app signs in to is news.
fn remember(app: &mut VectorcraftApp, mark: String) {
    if app.ui.artcraft.known != mark {
        app.ui.artcraft.known = mark;
        app.prefs_changed = true;
    }
}

/// The sign-in `saved`, ready for use. `None` when it holds no session.
fn login_of(host: &ArtCraftHost, saved: SavedSignIn) -> Result<Option<Login>, Error> {
    let (person, secret) = (saved.account.clone(), saved.session.clone());
    let session = Session::load(&FirstRead::giving(&*host.store, saved))?;
    Ok(session.map(|session| Login { person, secret, session }))
}

/// The sign-in this computer holds, for a picture that is finished while the app does not use ArtCraft. Asks the service
/// for nothing and shows nothing.
pub(crate) fn saved_login(host: &ArtCraftHost) -> Result<Option<Login>, Error> {
    host.store.get()?.map_or(Ok(None), |saved| login_of(host, saved))
}

/// Reads whose sign-in this computer holds and its balance. The service is asked only when somebody is signed in. Once
/// `cancel` is set, nothing more is read or asked, and nobody takes the answer.
fn read(host: &ArtCraftHost, failed_before: bool, cancel: &CancelToken, report: &Reporter) -> Found {
    let listed = match host.store.listed() {
        Ok(Some(listed)) => listed,
        Ok(None) => {
            report.send(News::ListHas(None));
            return Found::Nobody(SignedOut::ByChoice);
        }
        Err(_) => return Found::Unread,
    };
    report.send(News::ListHas(Some(listed.clone())));
    let Some(who) = Who::new(listed.id, &listed.name) else { return Found::Nobody(SignedOut::NotAccepted) };
    report.send(News::Listed(who.clone()));
    if cancel.is_cancelled() {
        return Found::Unread;
    }
    let saved = match host.store.get() {
        Ok(Some(saved)) => saved,
        Ok(None) => return Found::Nobody(SignedOut::ByChoice),
        Err(error) if error.kind == ErrorKind::Damaged => return Found::Nobody(SignedOut::NotAccepted),
        Err(_) => return Found::Locked(who),
    };
    report.send(News::Held(saved.session.clone()));
    // Another Craft app can have signed someone else in since the list was read. The balance is this session's.
    let Some(who) = Who::new(saved.account.id.clone(), &saved.account.username) else { return Found::Nobody(SignedOut::NotAccepted) };
    let Ok(Some(login)) = login_of(host, saved) else { return Found::Nobody(SignedOut::NotAccepted) };
    let session = login.session.clone();
    report.send(News::Opened(library::Opened::new(who.id.clone(), login.secret.clone(), host.account.library(&session))));
    report.send(News::Ready(login));
    if cancel.is_cancelled() {
        return Found::Unread;
    }
    match host.account.credits(&session) {
        Ok(credits) => return Found::Here(who, Some(credits.total)),
        Err(error) if error.kind == ErrorKind::Auth => return Found::Nobody(SignedOut::Ended),
        Err(_) => {}
    }
    // The service gives a session it can't read a general error, so a second one asks about the session itself.
    if failed_before && !cancel.is_cancelled() {
        match host.account.check_session(&session) {
            Ok(SessionCheck::SignedOut) => return Found::Nobody(SignedOut::Ended),
            Ok(SessionCheck::NotAccepted) => return Found::Nobody(SignedOut::NotAccepted),
            _ => {}
        }
    }
    Found::Here(who, None)
}

/// What a failed call says in the dialog.
fn problem_of(error: &Error) -> SignInProblem {
    match error.kind {
        ErrorKind::Network => SignInProblem::Unreachable,
        ErrorKind::RateLimited => SignInProblem::TooManyAttempts,
        ErrorKind::Storage => SignInProblem::NoSecureStorage,
        _ => SignInProblem::NotResponding,
    }
}

/// Whether the store can be read, so a sign-in can be saved in it. A damaged sign-in is removed: it can't be used, and
/// it would keep the new one from being saved.
fn store_is_ready(store: &dyn SharedSignIn) -> bool {
    store.usable().is_ok()
        && match Session::load(store) {
            Ok(_) => true,
            Err(error) => error.kind == ErrorKind::Damaged && ArtCraftAccount::forget_unreadable(&error, store).is_ok(),
        }
}

/// One sign-in: asks for a request, opens the browser, waits for the approval, then for the person's answer in
/// `answers`, and saves or ends the session.
fn sign_in(host: &ArtCraftHost, cancel: &CancelToken, answers: &Receiver<bool>, report: &Reporter) {
    if !store_is_ready(&*host.store) {
        return report.send(News::Stopped(SignInProblem::NoSecureStorage));
    }
    if cancel.is_cancelled() {
        return;
    }
    let pending = match host.account.start_sign_in() {
        Ok(pending) => pending,
        Err(error) => return report.send(News::Stopped(problem_of(&error))),
    };
    if cancel.is_cancelled() {
        return;
    }
    let Ok(code) = UserCode::new(&pending.code()) else { return report.send(News::Stopped(SignInProblem::NotResponding)) };
    report.send(News::Waiting(Approval::new(code, pending.time_left()), pending.link().clone()));
    if !(host.open_page)(pending.link().expose()) {
        report.send(News::Browser(false));
    }
    let approved = pending.wait(cancel, &mut |state| report.send(News::Interrupted(state == WaitState::Interrupted)));
    let unconfirmed = match approved {
        Ok(unconfirmed) => unconfirmed,
        Err(ended) => {
            match &ended.reason {
                EndReason::Declined => report.send(News::Stopped(SignInProblem::Declined)),
                EndReason::Expired => report.send(News::Stopped(SignInProblem::Expired)),
                EndReason::Failed(error) => report.send(News::Stopped(problem_of(error))),
                _ => {}
            }
            if let Some(open) = ended.still_open {
                report.send(News::LeftOpen(SignInProblem::NotEndedAfterCancel, open));
            } else if ended.maybe_open {
                report.send(News::MaybeOpen);
            }
            return;
        }
    };
    let account = unconfirmed.account();
    let who = Who::new(account.id.clone(), &account.username);
    let asked = who.map(|who| {
        report.send(News::Approved(who.name.clone()));
        (who, answers.recv().unwrap_or(false))
    });
    let who = match asked {
        Some((who, true)) => who,
        other => {
            if other.is_none() {
                report.send(News::Stopped(SignInProblem::NotResponding));
            }
            if let Err(open) = unconfirmed.reject() {
                report.send(News::LeftOpen(SignInProblem::NotEndedAfterCancel, open));
            }
            return;
        }
    };
    // The save reads the session it replaces first.
    let store = FirstRead::watching(&*host.store);
    match unconfirmed.confirm(&store) {
        Ok(confirmed) => {
            report.send(News::Saved(who, store.session()));
            if let Some(open) = confirmed.replaced {
                report.send(News::LeftOpen(SignInProblem::OldAccountNotEnded, open));
            }
        }
        Err(SaveFailed { still_open, not_restored, .. }) => {
            if let Some(open) = not_restored.and_then(|lost| lost.earlier) {
                report.send(News::Displaced(Displaced { session: store.session(), open }));
            }
            report.send(News::NotSaved);
            if let Some(open) = still_open {
                report.send(News::LeftOpen(SignInProblem::NotEndedAfterCancel, open));
            }
        }
    }
}

/// Signs out: on ArtCraft and here, or with `here_only` on this computer alone. Signs out the sign-in of an earlier try,
/// `tried`, or the one of the account `shown` on the page, and leaves any other that another Craft app saved since.
fn sign_out(host: &ArtCraftHost, here_only: bool, shown: Option<&str>, tried: Option<SavedSignIn>) -> News {
    let store = &*host.store;
    let (failed, tried) = match store.get() {
        Ok(None) => return News::SignedOut,
        Ok(Some(saved)) => {
            let same = match &tried {
                Some(tried) => tried.session == saved.session,
                None => shown.is_none_or(|shown| shown == saved.account.id),
            };
            if !same {
                return News::Replaced;
            }
            let this = FirstRead::giving(store, saved.clone());
            let failed = if here_only {
                let removed = Session::load(&this).and_then(|session| session.map_or(Ok(()), |session| ArtCraftAccount::forget(&session, store)));
                removed.err().map(|error| (error, false))
            } else {
                // Without an ended session, an error of the store itself is still one of this computer.
                host.account.sign_out(&this).err().map(|failed| {
                    let unreachable = !failed.ended && !matches!(failed.error.kind, ErrorKind::Storage | ErrorKind::Damaged);
                    (failed.error, unreachable)
                })
            };
            (failed, Some(saved))
        }
        Err(error) => (Some((error, false)), tried),
    };
    match failed {
        None => News::SignedOut,
        // A damaged sign-in has no session to end, so removing it is all there is to do.
        Some((error, _)) if error.kind == ErrorKind::Damaged => match ArtCraftAccount::forget_unreadable(&error, store) {
            Ok(()) => News::SignedOut,
            Err(_) => News::NotSignedOut { unreachable: false, tried },
        },
        Some((_, unreachable)) => News::NotSignedOut { unreachable, tried },
    }
}

/// Reads the sign-in and the balance, unless a reading runs. `asked`: the person asked for it.
pub(crate) fn start_reading(app: &mut VectorcraftApp, ctx: &Context, asked: bool) {
    let Some(host) = host(app) else { return };
    let runtime = &mut app.artcraft_account;
    if runtime.read.is_some() {
        return;
    }
    runtime.charged = false;
    let failed_before = runtime.failures > 0;
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let job = runtime.start(ctx, move |report| {
        let found = read(&host, failed_before, &stop, report);
        report.send(News::Read(found));
    });
    runtime.read = Some(Reading { job, cancel, asked, opened: false });
    runtime.unread = false;
    runtime.read_at = Some(ctx.input(|input| input.time));
    if let Some(Account::SignedIn(signed_in)) = &mut runtime.account {
        signed_in.refreshing = true;
    }
}

/// Drops a reading that runs and starts another, after a change that makes its answer old.
pub(crate) fn read_anew(app: &mut VectorcraftApp, ctx: &Context) {
    app.artcraft_account.read = None;
    app.artcraft_account.failures = 0;
    start_reading(app, ctx, true);
}

/// Reads the balance again after a picture was charged. A reading that runs began before that, so it is dropped. While a
/// sign-in is under way this waits until it is saved or given up ([`tick`]).
pub(crate) fn read_after_charge(app: &mut VectorcraftApp, ctx: &Context) {
    app.artcraft_account.charged = true;
    if app.artcraft_account.sign_in.is_none() {
        app.artcraft_account.read = None;
        start_reading(app, ctx, false);
    }
}

/// Shows what the reading `asked` for found.
fn show_found(app: &mut VectorcraftApp, found: Found, asked: bool) {
    match found {
        Found::Nobody(why) => {
            // A session that was there and has ended came as [`News::Held`] before.
            sort_displaced(&mut app.artcraft_account, None);
            app.artcraft_account.login = None;
            // An account this app knew is gone from the list: another Craft app signed out.
            let gone = why == SignedOut::ByChoice && !app.ui.artcraft.known.is_empty();
            if gone {
                remember(app, String::new());
            }
            let runtime = &mut app.artcraft_account;
            runtime.failures = 0;
            // Nobody has signed in since the page said why nobody is signed in.
            if why == SignedOut::ByChoice && !gone && matches!(runtime.account, Some(Account::SignedOut(_))) {
                return;
            }
            runtime.account = Some(Account::SignedOut(if gone { SignedOut::Ended } else { why }));
        }
        Found::Unread => no_answer(app),
        Found::Locked(who) => {
            let runtime = &mut app.artcraft_account;
            if asked && matches!(runtime.account, Some(Account::Locked(_))) {
                runtime.notices.still_locked();
            }
            runtime.login.take_if(|login| login.person.id != who.id);
            runtime.shown = Some(who.id);
            runtime.account = Some(Account::Locked(who.name));
        }
        Found::Here(who, credits) => {
            let mark = who.mark();
            if app.ui.artcraft.known != mark {
                app.artcraft_account.from_other_app = Some(who.id.clone());
                remember(app, mark);
            }
            // The list can have changed since the reading took the account from it. Another account there by now is news.
            let is_read = |listed: &ListedAccount| listed.id == who.id;
            if !app.artcraft_account.on_list.as_ref().is_some_and(is_read) {
                app.artcraft_account.on_list = host(app).and_then(|host| host.store.listed().ok().flatten()).filter(is_read);
            }
            let runtime = &mut app.artcraft_account;
            runtime.failures = if credits.is_some() { 0 } else { runtime.failures.saturating_add(1) };
            let balance = runtime.balance(&who.id, credits);
            let from_other_app = runtime.from_other_app.as_ref() == Some(&who.id);
            runtime.shown = Some(who.id);
            runtime.account = Some(Account::SignedIn(SignedIn::new(who.name, balance).from_other_app(from_other_app)));
        }
    }
}

/// The store holds the session `held`, or none: a displaced session that is not that one is still open.
fn sort_displaced(runtime: &mut Runtime, held: Option<&Secret>) {
    for displaced in std::mem::take(&mut runtime.displaced) {
        if !displaced.is_saved(held) {
            runtime.left_open.push((SignInProblem::OldAccountNotEnded, displaced.open));
            runtime.left_open_told = false;
        }
    }
}

/// Opens the Sign In dialog and starts a sign-in in it. `replaces`: the new account takes the place of the one signed
/// in.
fn begin_sign_in(app: &mut VectorcraftApp, nested: &mut DialogHost, ctx: &Context, replaces: bool) {
    let Some(host) = host(app) else { return };
    let runtime = &app.artcraft_account;
    if runtime.sign_in.is_some() {
        return;
    }
    if runtime.sign_out.as_ref().is_some_and(|out| out.job.is_some()) {
        app.status(tl!("ArtCraft is still signing out. Try again in a moment."));
        return;
    }
    // Its dialog has the name of the new one, and closes or changes when its job is over.
    if runtime.ending.as_ref().is_some_and(|ending| ending.job.is_some()) {
        app.status(tl!("ArtCraft is still ending an earlier sign-in. Try again in a moment."));
        return;
    }
    let mut dialog = SignInDialog::new(crate::os_window::name()).page_name(PAGE_NAME);
    if replaces {
        dialog = dialog.replaces(host.installation);
    }
    let dialog = nested.open(dialog);
    run_sign_in(app, ctx, host, dialog);
}

/// Starts a sign-in in the open `dialog`, in place of one that stopped there.
fn run_sign_in(app: &mut VectorcraftApp, ctx: &Context, host: ArtCraftHost, dialog: DialogId) {
    let runtime = &mut app.artcraft_account;
    let cancel = CancelToken::new();
    let (answer, answers) = channel();
    let stop = cancel.clone();
    let job = runtime.start(ctx, move |report| sign_in(&host, &stop, &answers, report));
    runtime.finishing.insert(job);
    runtime.sign_in = Some(SignIn {
        job,
        cancel,
        answer: Some(answer),
        link: None,
        dialog: Some(dialog),
        name: None,
        no_browser: false,
        interrupted: false,
        stopped: false,
    });
}

/// Opens the approval page of the sign-in once more, away from the interface thread.
fn open_page_again(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(host) = host(app) else { return };
    let runtime = &mut app.artcraft_account;
    let Some((job, link)) = runtime.sign_in.as_ref().and_then(|sign_in| Some((sign_in.job, sign_in.link.clone()?))) else { return };
    // The news is the sign-in's, so it carries the sign-in's number.
    let report = runtime.reporter(job, ctx);
    runtime.start(ctx, move |_| report.send(News::Browser((host.open_page)(link.expose()))));
}

/// The open Sign In dialog of the sign-in `job`.
fn dialog_of<'d>(app: &mut VectorcraftApp, nested: Option<&'d mut DialogHost>, job: u64) -> Option<&'d mut SignInDialog> {
    let id = app.artcraft_account.sign_in_of(job)?.dialog?;
    nested?.get_mut_by_id::<SignInDialog>(id)
}

/// Shows what stands in the way of the waiting sign-in `job`.
fn show_trouble(app: &mut VectorcraftApp, nested: Option<&mut DialogHost>, job: u64) {
    let Some(sign_in) = app.artcraft_account.sign_in_of(job) else { return };
    let trouble = if sign_in.no_browser { Some(WaitTrouble::BrowserDidNotOpen) } else { sign_in.interrupted.then_some(WaitTrouble::Interrupted) };
    if let Some(dialog) = dialog_of(app, nested, job)
        && let SignInStage::Waiting(approval) = dialog.current().clone()
    {
        dialog.set_stage(SignInStage::Waiting(approval.trouble(trouble)));
    }
}

/// The sign-in `job` stopped because of `problem`: its dialog says so.
fn stop(app: &mut VectorcraftApp, nested: Option<&mut DialogHost>, job: u64, problem: SignInProblem) {
    let Some(sign_in) = app.artcraft_account.sign_in_of(job) else { return };
    sign_in.stopped = true;
    sign_in.link = None;
    if let Some(dialog) = dialog_of(app, nested, job) {
        dialog.set_stage(SignInStage::Stopped(problem));
    }
}

/// The browser approved the sign-in `job` as `name`: the dialog gives way to the question whether that is the person,
/// and the window comes forward.
fn ask_identity(app: &mut VectorcraftApp, nested: Option<&mut DialogHost>, ctx: &Context, job: u64, name: AccountName) {
    let viewport = app.artcraft_account.viewport.unwrap_or(egui::ViewportId::ROOT);
    let Some(sign_in) = app.artcraft_account.sign_in_of(job) else { return };
    let (Some(nested), Some(dialog)) = (nested, sign_in.dialog) else { return };
    if !nested.stack().contains(dialog) {
        // Preferences closed the dialog: [`settle`] gives the sign-in up.
        return;
    }
    nested.cancel_by_id(ctx, dialog);
    sign_in.link = None;
    sign_in.name = Some(name.clone());
    sign_in.dialog = Some(nested.open(IdentityDialog::new(name)));
    ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
}

/// Takes one report of a job. `nested` is the dialogs of the open Preferences window.
fn take(app: &mut VectorcraftApp, mut nested: Option<&mut DialogHost>, ctx: &Context, Update { job, news }: Update) {
    let reading = app.artcraft_account.read.as_ref().filter(|read| read.job == job).map(|read| read.asked);
    match news {
        News::ListHas(listed) => {
            if reading.is_some() {
                app.artcraft_account.on_list = listed;
            }
        }
        News::Listed(who) => {
            let runtime = &mut app.artcraft_account;
            if reading.is_some() && matches!(runtime.account, None | Some(Account::SignedOut(SignedOut::ByChoice))) {
                runtime.shown = Some(who.id);
                runtime.account = Some(Account::SignedIn(SignedIn::new(who.name, Balance::Loading)));
            }
        }
        News::Held(held) => {
            if reading.is_some() {
                sort_displaced(&mut app.artcraft_account, Some(&held));
            }
        }
        News::Opened(opened) => {
            if let Some(read) = app.artcraft_account.read.as_mut().filter(|read| read.job == job) {
                read.opened = true;
                if !app.artcraft_account.library.open(opened) {
                    // The store still holds the session that the service refused.
                    app.artcraft_account.read = None;
                    show_found(app, Found::Nobody(SignedOut::Ended), false);
                }
            }
        }
        News::Ready(login) => {
            if reading.is_some() {
                let runtime = &mut app.artcraft_account;
                // From now on the panel pays with this session, so its account is shown before its balance is read.
                if matches!(runtime.account, Some(Account::SignedIn(_) | Account::Locked(_)))
                    && runtime.shown.as_ref() != Some(&login.person.id)
                    && let Some(who) = Who::new(login.person.id.clone(), &login.person.username)
                {
                    runtime.shown = Some(who.id);
                    runtime.account = Some(Account::SignedIn(SignedIn::new(who.name, Balance::Loading)));
                }
                runtime.login = Some(login);
            }
        }
        News::Library(answer) => library::take(app, ctx, job, Some(answer)),
        News::Read(found) => {
            if let Some(asked) = reading {
                app.artcraft_account.read = None;
                show_found(app, found, asked);
            }
        }
        News::Waiting(approval, link) => {
            let Some(sign_in) = app.artcraft_account.sign_in_of(job) else { return };
            sign_in.link = Some(link);
            if let Some(dialog) = dialog_of(app, nested, job) {
                dialog.set_stage(SignInStage::Waiting(approval));
            }
        }
        News::Browser(opened) => {
            if let Some(sign_in) = app.artcraft_account.sign_in_of(job) {
                sign_in.no_browser = !opened;
                show_trouble(app, nested, job);
            }
        }
        News::Interrupted(lost) => {
            if let Some(sign_in) = app.artcraft_account.sign_in_of(job) {
                sign_in.interrupted = lost;
                show_trouble(app, nested, job);
            }
        }
        News::Stopped(problem) => stop(app, nested, job, problem),
        News::Approved(name) => ask_identity(app, nested, ctx, job, name),
        News::Saved(who, replaced) => {
            remember(app, who.mark());
            let listed = host(app).and_then(|host| host.store.listed().ok().flatten());
            let runtime = &mut app.artcraft_account;
            // The store had not lost this one after all.
            runtime.displaced.retain(|displaced| !displaced.is_saved(replaced.as_ref()));
            if runtime.sign_in_of(job).is_some() {
                runtime.sign_in = None;
            }
            runtime.from_other_app = None;
            runtime.login = None;
            // Another one there by now is news, as is this one when the list could not be read.
            runtime.on_list = listed.filter(|listed| listed.id == who.id);
            runtime.shown = Some(who.id);
            // Turned off while it was being saved: the page reads it when ArtCraft is on again.
            runtime.account = app.ui.artcraft.on.then(|| Account::SignedIn(SignedIn::new(who.name, Balance::Loading)));
            read_anew(app, ctx);
        }
        News::NotSaved => not_saved(app, nested, ctx, job),
        News::Displaced(displaced) => app.artcraft_account.displaced.push(displaced),
        News::LeftOpen(problem, open) => {
            app.artcraft_account.left_open.push((problem, open));
            // The dialog that tries again says how it went once its job is over.
            if app.artcraft_account.ending.as_ref().and_then(|ending| ending.job) != Some(job) {
                app.artcraft_account.left_open_told = false;
            }
        }
        News::MaybeOpen => maybe_open(app),
        News::TriedAll => {
            if let Some(ending) = app.artcraft_account.ending.as_mut().filter(|ending| ending.job == Some(job)) {
                ending.done = true;
            }
        }
        News::SignedOut => {
            remember(app, String::new());
            if app.artcraft_account.sign_out.as_ref().is_some_and(|out| out.job == Some(job) && out.forget) {
                crate::artcraft_generate::forget_description(app);
            }
            let listed = host(app).map(|host| host.store.listed());
            let runtime = &mut app.artcraft_account;
            runtime.read = None;
            runtime.failures = 0;
            runtime.last = None;
            runtime.from_other_app = None;
            runtime.login = None;
            // The list can still have the account, whose session is gone. Another one, or another sign-in of the same one, is
            // new. A list that was not read may have the account as it was.
            let out = runtime.sign_out.as_ref().filter(|out| out.job == Some(job));
            let (gone, before) = out.map_or((&runtime.shown, &runtime.on_list), |out| (&out.shown, &out.on_list));
            let is_gone = |listed: &ListedAccount| match before {
                Some(before) if before.id == listed.id => before.sign_in == listed.sign_in,
                _ => gone.as_ref().is_none_or(|gone| *gone == listed.id),
            };
            runtime.on_list = match listed {
                Some(Ok(listed)) => listed.filter(is_gone),
                _ => before.clone(),
            };
            runtime.account = Some(Account::SignedOut(SignedOut::ByChoice));
            match sign_out_dialog(app, nested, job) {
                Some(dialog) => dialog.finish(),
                None => app.status(tl!("Signed out of ArtCraft.")),
            }
        }
        News::DescriptionsLeft => {
            app.status(tl!(
                "Signed out of ArtCraft. Descriptions of pictures that are not done, or that could not be removed, stay on this computer."
            ));
        }
        News::Replaced => {
            if let Some(dialog) = sign_out_dialog(app, nested, job) {
                dialog.finish();
            }
            app.status(tl!("Nobody was signed out: another Craft app changed the sign-in. Check the account and try again."));
            read_anew(app, ctx);
        }
        News::NotSignedOut { unreachable, tried } => {
            if let Some(out) = app.artcraft_account.sign_out.as_mut().filter(|out| out.job == Some(job)) {
                out.tried = tried;
            }
            match (sign_out_dialog(app, nested, job), unreachable) {
                (Some(dialog), true) => dialog.unreachable(),
                (Some(dialog), false) => dialog.not_removed(),
                (None, true) => app.status(tl!("Couldn't sign out: ArtCraft could not be reached.")),
                (None, false) => app.status(tl!("Couldn't sign out: this computer could not remove the sign-in.")),
            }
        }
        News::Over => {
            app.artcraft_account.finishing.remove(&job);
            // What follows is for a job that ended without its answer: its thread did not start, or it panicked.
            if reading.is_some() {
                no_answer(app);
            }
            if let Some(sign_in) = app.artcraft_account.sign_in_of(job).filter(|sign_in| !sign_in.stopped) {
                if sign_in.dialog.is_none() {
                    not_saved(app, nested.as_deref_mut(), ctx, job);
                } else {
                    stop(app, nested.as_deref_mut(), job, SignInProblem::NotResponding);
                }
            }
            if let Some(dialog) = sign_out_dialog(app, nested.as_deref_mut(), job) {
                dialog.not_removed();
            }
            library::take(app, ctx, job, None);
            ended(app, nested, job);
        }
    }
}

/// A reading ended without an answer: the account stays as it was, and its balance is not known.
fn no_answer(app: &mut VectorcraftApp) {
    let runtime = &mut app.artcraft_account;
    runtime.read = None;
    runtime.failures = runtime.failures.saturating_add(1);
    match &mut runtime.account {
        Some(Account::SignedIn(signed_in)) => {
            signed_in.refreshing = false;
            match signed_in.balance {
                Balance::Loading => signed_in.balance = Balance::Unknown(None),
                Balance::Known(credits) => {
                    let today = DateTime::from_system(SystemTime::now(), TimeZone::Local).date;
                    let last = runtime.last.as_ref().filter(|(_, last, _)| *last == credits);
                    signed_in.balance = Balance::Unknown(last.map(|&(_, credits, at)| LastBalance::new(credits, at, today)));
                }
                _ => {}
            }
        }
        Some(_) => {}
        None => runtime.unread = true,
    }
}

/// The confirmed sign-in `job` was not saved: a dialog says so, and the page reads again who is signed in. Without
/// Preferences, or when ArtCraft was turned off meanwhile, the status bar says it.
fn not_saved(app: &mut VectorcraftApp, nested: Option<&mut DialogHost>, ctx: &Context, job: u64) {
    if let Some(sign_in) = app.artcraft_account.sign_in_of(job)
        && let Some(nested) = nested
    {
        let failed = SignInStage::Stopped(SignInProblem::NotSaved);
        sign_in.dialog = Some(nested.open(SignInDialog::new(crate::os_window::name()).page_name(PAGE_NAME).stage(failed)));
        sign_in.stopped = true;
    } else {
        app.artcraft_account.sign_in.take_if(|sign_in| sign_in.job == job);
        app.status(tl!("This computer could not save your ArtCraft sign-in, so you are not signed in."));
    }
    app.artcraft_account.account = None;
    read_anew(app, ctx);
}

/// The answer of the sign-out `job` is here: its dialog, when it is still open.
fn sign_out_dialog<'d>(app: &mut VectorcraftApp, nested: Option<&'d mut DialogHost>, job: u64) -> Option<&'d mut SignOutDialog> {
    let out = app.artcraft_account.sign_out.as_mut().filter(|out| out.job == Some(job))?;
    out.job = None;
    nested?.get_mut_by_id::<SignOutDialog>(out.dialog)
}

/// Nothing here can tell whether ArtCraft still accepts a session, or end it.
fn maybe_open(app: &mut VectorcraftApp) {
    app.status(tl!("ArtCraft's last answer was lost. If it signed this app in, that sign-in ends by itself."));
}

/// The job that tried again to end the open sessions is over. The dialog closes when none is left, and otherwise says
/// so once more.
fn ended(app: &mut VectorcraftApp, nested: Option<&mut DialogHost>, job: u64) {
    let runtime = &mut app.artcraft_account;
    let Some(ending) = runtime.ending.as_mut().filter(|ending| ending.job == Some(job)) else { return };
    ending.job = None;
    let (id, done) = (ending.dialog, std::mem::take(&mut ending.done));
    while let Some(left) = next_left(&ending.left) {
        runtime.left_open.push(left);
    }
    let dialog = nested.filter(|nested| nested.stack().contains(id));
    match (runtime.left_open.first().map(|(problem, _)| *problem), dialog) {
        (None, dialog) => {
            if let Some(nested) = dialog {
                nested.close_by_id(id);
            }
            // A job that broke off lost the session it was ending, and nobody knows whether that worked.
            if done { app.status(tl!("ArtCraft ended the sign-in.")) } else { maybe_open(app) }
        }
        (Some(problem), Some(nested)) => {
            if let Some(dialog) = nested.get_mut_by_id::<SignInDialog>(id) {
                dialog.set_stage(SignInStage::Stopped(problem));
            }
        }
        (Some(_), None) => runtime.left_open_told = false,
    }
}

/// After the news: gives up a sign-in whose dialog was closed, tells of a session that is still open, and clears the
/// clipboard of a link that no longer waits.
fn settle(app: &mut VectorcraftApp, nested: Option<&mut DialogHost>) {
    let open = |id: DialogId| nested.as_ref().is_some_and(|nested| nested.stack().contains(id));
    let runtime = &mut app.artcraft_account;
    runtime.sign_in.take_if(|sign_in| sign_in.dialog.is_some_and(|id| !open(id)));
    runtime.sign_out.take_if(|out| out.job.is_none() && !open(out.dialog));
    runtime.ending.take_if(|ending| ending.job.is_none() && !open(ending.dialog));
    runtime.switching.take_if(|id| !open(*id));
    if runtime.copied.is_some() && runtime.sign_in.as_ref().is_none_or(|sign_in| sign_in.link.is_none()) {
        clear_copied_link(app);
    }
    let runtime = &mut app.artcraft_account;
    if runtime.left_open_told || runtime.sign_in.is_some() || runtime.ending.is_some() {
        return;
    }
    runtime.left_open_told = true;
    let Some(&(problem, _)) = runtime.left_open.first() else { return };
    if let Some(nested) = nested {
        let dialog = SignInDialog::new(crate::os_window::name()).stage(SignInStage::Stopped(problem));
        runtime.ending = Some(Ending { dialog: nested.open(dialog), job: None, left: LeftOpen::default(), done: false });
    } else {
        // The page says it again, with Try Again, when it is next opened.
        app.status(tl!("An ArtCraft sign-in could not be ended. Open the ArtCraft Account page in Preferences to try again."));
    }
}

/// Clears the clipboard when it still holds the approval link Copy Link put there.
fn clear_copied_link(app: &mut VectorcraftApp) {
    // While automation acts, the clipboard takes no writes: the next frame tries again.
    if app.clipboard.is_synthetic() {
        return;
    }
    let Some(link) = app.artcraft_account.copied.take() else { return };
    if !app.clipboard.readable_any_time() {
        return;
    }
    let cleared = match app.clipboard.read_text() {
        Ok(Some(text)) if text == link.expose() => app.clipboard.write(&[]).is_ok(),
        Ok(_) => true,
        Err(_) => false,
    };
    // Another program holds the clipboard open: a later frame tries again, a limited number of times.
    let tries = &mut app.artcraft_account.clear_tries;
    *tries = if cleared { 0 } else { *tries + 1 };
    if (1..CLEAR_TRIES).contains(tries) {
        app.artcraft_account.copied = Some(link);
    } else {
        *tries = 0;
    }
}

/// Forgets the account that was read when the shared list has another one now, a new sign-in of the same one, or none:
/// until the page reads it again, the list says whether somebody is signed in ([`access`], [`signed_out`]). An account
/// whose password storage is locked stays, since reading it again can ask for the password. A sign-in that runs can be
/// canceled, and a reading that runs can have loaded the account from before the change, so the list is looked at again
/// after them ([`tick`]).
fn forget_if_changed(app: &mut VectorcraftApp) {
    let Some(host) = host(app) else { return };
    let runtime = &mut app.artcraft_account;
    runtime.look_at_list = runtime.read.is_some() || runtime.sign_in.is_some();
    if runtime.look_at_list || matches!(runtime.account, None | Some(Account::Locked(_))) {
        return;
    }
    // A list that can't be read says nothing about who is signed in.
    let Ok(listed) = host.store.listed() else { return };
    if !same_sign_in(listed.as_ref(), runtime.on_list.as_ref()) {
        runtime.listed = Some(listed.is_some());
        runtime.on_list = listed;
        runtime.account = None;
        runtime.login = None;
    }
}

/// Once a frame: takes the jobs' news and shows it.
pub(crate) fn tick(app: &mut VectorcraftApp, ctx: &Context) {
    library::note_input(app);
    if app.services.artcraft.is_none() {
        return;
    }
    // Another Craft app may have signed in or out while the person was there.
    if ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
        app.artcraft_account.listed = None;
        forget_if_changed(app);
    }
    library::forget_closed(app);
    prefs_dialog::with_nested(app, |app, mut nested| {
        if nested.is_none() {
            // The next Preferences window counts its passes from the start.
            app.artcraft_account.page = Seen::default();
            app.artcraft_account.sign_in_asked = false;
        }
        while let Ok(update) = app.artcraft_account.updates.1.try_recv() {
            take(app, nested.as_deref_mut(), ctx, update);
        }
        let runtime = &app.artcraft_account;
        if runtime.look_at_list && runtime.read.is_none() && runtime.sign_in.is_none() {
            forget_if_changed(app);
        }
        if let Some(action) = app.artcraft_account.wanted.take()
            && let Some(nested) = nested.as_deref_mut()
            && let Some(host) = host(app)
        {
            act(app, nested, ctx, host.installation, action);
        }
        settle(app, nested);
    });
    library::tick(app, ctx);
    if app.artcraft_account.charged && app.artcraft_account.sign_in.is_none() {
        read_after_charge(app, ctx);
    }
    if app.artcraft_account.clear_tries > 0 {
        ctx.request_repaint_after(CLEAR_AGAIN);
    }
}

/// After the Preferences window's dialogs ran: does what the person asked for in the account's dialogs. The dialogs drop
/// what automation presses, apart from a press that cancels.
pub(crate) fn answers(app: &mut VectorcraftApp, nested: &mut DialogHost, ctx: &Context) {
    app.artcraft_account.viewport = Some(ctx.viewport_id());
    if let Some(id) = app.artcraft_account.switching
        && let Some(answer) = nested.take_by_id::<StandardPrompt>(id)
    {
        app.artcraft_account.switching = None;
        // Unlike the account's dialogs, this one also takes a press of automation.
        if answer.ok().is_some_and(|answer| answer.choice == PromptChoice::Proceed) && by_person(app) {
            begin_sign_in(app, nested, ctx, true);
        }
    }
    sign_in_answers(app, nested, ctx);
    let Some(host) = app.services.artcraft.clone() else { return };
    let runtime = &mut app.artcraft_account;
    let mut help = false;
    if let Some(ending) = &mut runtime.ending
        && let Some(request) = nested.get_mut_by_id::<SignInDialog>(ending.dialog).and_then(SignInDialog::take_request)
    {
        help = request == SignInRequest::Help;
        if request == SignInRequest::TryAgain && ending.job.is_none() {
            let left = LeftOpen::new(Mutex::new(std::mem::take(&mut runtime.left_open)));
            ending.left = Arc::clone(&left);
            let job = runtime.start(ctx, move |report| {
                while let Some((problem, open)) = next_left(&left) {
                    if let Err(open) = open.end() {
                        report.send(News::LeftOpen(problem, open));
                    }
                }
                report.send(News::TriedAll);
            });
            runtime.finishing.insert(job);
            if let Some(ending) = &mut runtime.ending {
                ending.job = Some(job);
            }
        }
    }
    if let Some(out) = runtime.sign_out.as_ref().filter(|out| out.job.is_none())
        && let Some(request) = nested.get_mut_by_id::<SignOutDialog>(out.dialog).and_then(SignOutDialog::take_request)
    {
        let here_only = matches!(request, SignOutRequest::RemoveHere { .. });
        let forget = matches!(request, SignOutRequest::SignOut { forget: true, .. } | SignOutRequest::RemoveHere { forget: true, .. });
        let (shown, tried) = (out.shown.clone(), out.tried.clone());
        app.artcraft_generate.stop_unsent();
        let job = runtime.start(ctx, move |report| {
            let account = tried.as_ref().map(|tried| tried.account.id.clone()).or_else(|| shown.clone());
            let news = sign_out(&host, here_only, shown.as_deref(), tried);
            let left = match (forget, &news, &host.folders, account) {
                (true, News::SignedOut, Some(folders), Some(account)) => !crate::artcraft_generate::forget_pictures(folders, &account),
                _ => false,
            };
            report.send(news);
            if left {
                report.send(News::DescriptionsLeft);
            }
        });
        runtime.finishing.insert(job);
        if let Some(out) = &mut runtime.sign_out {
            out.job = Some(job);
            out.forget = forget;
        }
    }
    if help {
        app.open_url(Address::Help.address());
    }
}

/// The answers of the sign-in's own dialogs.
fn sign_in_answers(app: &mut VectorcraftApp, nested: &mut DialogHost, ctx: &Context) {
    let Some(sign_in) = &mut app.artcraft_account.sign_in else { return };
    let Some(id) = sign_in.dialog else { return };
    match nested.take_by_id::<IdentityDialog>(id) {
        Some(DialogResult::Ok(())) => {
            if let Some(answer) = sign_in.answer.take() {
                // A job that ended says so itself.
                let _ = answer.send(true);
            }
            sign_in.dialog = None;
            let name = sign_in.name.take();
            // A reading that runs now would answer for the account before.
            app.artcraft_account.read = None;
            app.artcraft_account.login = None;
            app.artcraft_account.account = name.map(|name| Account::SignedIn(SignedIn::new(name, Balance::Loading)));
            return;
        }
        Some(_) => {
            app.artcraft_account.sign_in = None;
            return;
        }
        None => {}
    }
    let Some(request) = nested.get_mut_by_id::<SignInDialog>(id).and_then(SignInDialog::take_request) else { return };
    match request {
        SignInRequest::OpenPageAgain => open_page_again(app, ctx),
        SignInRequest::CopyLink => {
            if let Some(link) = sign_in.link.clone() {
                match app.clipboard.write_text(link.expose()) {
                    Ok(_) => {
                        app.artcraft_account.copied = Some(link);
                        app.status(tl!("Link copied."));
                    }
                    Err(_) => app.status(tl!("Couldn't copy the link to the clipboard.")),
                }
            }
        }
        SignInRequest::TryAgain => {
            let Some(host) = host(app) else { return };
            let Some(dialog) = nested.get_mut_by_id::<SignInDialog>(id) else { return };
            // The dialog also stops by itself, when it has counted down to the end before the job has.
            if matches!(dialog.current(), SignInStage::Stopped(_)) {
                if !earlier_first(app, id, dialog) {
                    dialog.set_stage(SignInStage::Opening);
                    run_sign_in(app, ctx, host, id);
                }
            } else {
                // The browser did not open.
                open_page_again(app, ctx);
            }
        }
        SignInRequest::Help => app.open_url(Address::Help.address()),
        _ => {}
    }
}

/// Whether a session the stopped sign-in in `dialog` left behind comes before a new sign-in. The dialog then offers to
/// end it, once: a person who was told of it already can sign in again without that. While a reading finds out whether
/// the store lost a session, the person has to wait. When the reading could not tell, the new sign-in goes on: it says
/// itself when the store can't be used, and a later reading tells.
fn earlier_first(app: &mut VectorcraftApp, id: DialogId, dialog: &mut SignInDialog) -> bool {
    let runtime = &mut app.artcraft_account;
    if !runtime.displaced.is_empty() && runtime.read.is_some() {
        dialog.set_stage(dialog.current().clone());
        app.status(tl!("Still checking your earlier ArtCraft sign-in. Try again in a moment."));
        return true;
    }
    let Some(&(problem, _)) = runtime.left_open.first().filter(|_| !runtime.left_open_told) else { return false };
    runtime.left_open_told = true;
    runtime.sign_in = None;
    runtime.ending = Some(Ending { dialog: id, job: None, left: LeftOpen::default(), done: false });
    dialog.set_stage(SignInStage::Stopped(problem));
    true
}

/// Draws the page. Returns the page the person asked to go to.
pub(super) fn page(app: &mut VectorcraftApp, nested: &mut DialogHost, ui: &mut Ui) -> Option<&'static str> {
    let asked = Checkbox::new(Bind::given(app.ui.artcraft.on)).label(tl!(USE_ARTCRAFT)).show(ui).value().copied();
    if let Some(on) = asked.filter(|on| *on != app.ui.artcraft.on && by_person(app)) {
        turn(app, ui.ctx(), on);
    }
    let Some(host) = host(app) else {
        let off = tl!(
            "This app does not use ArtCraft now. Turn it on to sign in and see your credits. A sign-in saved on this computer stays until you sign out."
        );
        Text::new(off).shade(Shade::Muted).show(ui);
        let running = crate::artcraft_generate::finishing(app);
        if running > 0 {
            let still = crate::i18n::tn(running, "{n} picture is still being finished.", "{n} pictures are still being finished.");
            Text::new(still).shade(Shade::Muted).show(ui);
        }
        return None;
    };
    Divider::horizontal().show(ui);
    read_when_due(app, ui.ctx(), Place::Page);
    if app.artcraft_account.sign_in_asked && app.artcraft_account.account.is_some() && by_person(app) {
        app.artcraft_account.sign_in_asked = false;
        // Signed in meanwhile, or signed in with a locked storage: the page says so.
        if matches!(app.artcraft_account.account, Some(Account::SignedOut(_))) {
            begin_sign_in(app, nested, ui.ctx(), false);
        }
    }
    let runtime = &mut app.artcraft_account;
    let Some(account) = &runtime.account else {
        not_read(app, ui);
        return None;
    };
    let signed_in = matches!(account, Account::SignedIn(_));
    let action = AccountPage::new(crate::os_window::name(), account, host.installation, &mut runtime.notices).show(ui);
    if signed_in && let Some(shown) = crate::artcraft_generate::permission(app) {
        let today = DateTime::from_system(SystemTime::now(), TimeZone::Local).date;
        if PermissionRow::new(shown, today).show(ui) && by_person(app) {
            crate::artcraft_generate::forbid(app, ui.ctx());
        }
    }
    let action = action.filter(|_| by_person(app))?;
    act(app, nested, ui.ctx(), host.installation, action)
}

/// What stands in place of the account until a reading has found it.
pub(crate) fn not_read(app: &mut VectorcraftApp, ui: &mut Ui) {
    if !app.artcraft_account.unread {
        Text::new(tl!("Checking your ArtCraft sign-in…")).shade(Shade::Muted).show(ui);
        return;
    }
    Text::new(tl!("This computer's list of signed-in accounts could not be read.")).show(ui);
    if Button::new(tl!("Try Again")).show(ui).clicked() && by_person(app) {
        start_reading(app, ui.ctx(), true);
    }
}

/// Does what the person asked for about the account in the Generate Image panel. Signing in and out go on in the page.
pub(crate) fn act_from_panel(app: &mut VectorcraftApp, ctx: &Context, action: AccountAction) {
    match action {
        AccountAction::SignIn | AccountAction::UseAnother | AccountAction::SignOut => {
            prefs_dialog::go_to(app, super::PAGE);
            app.artcraft_account.wanted = Some(action);
            ctx.request_repaint();
        }
        AccountAction::Refresh | AccountAction::TryAgain => start_reading(app, ctx, true),
        AccountAction::Open(page) => open_site(app, page),
        AccountAction::AiIntegrations if app.agents.is_some() => prefs_dialog::go_to(app, crate::agents::PAGE_TITLE),
        AccountAction::AiIntegrations => app.status(tl!("AI Integrations is not available in this window.")),
        _ => {}
    }
}

/// Opens `page` of ArtCraft's website.
fn open_site(app: &mut VectorcraftApp, page: WebPage) {
    let address = match page {
        WebPage::BuyCredits => Address::BuyCredits.address(),
        WebPage::AboutCredits => Address::AboutCredits.address(),
        WebPage::Website => Address::Account.address(),
        WebPage::Help => Address::Help.address(),
        WebPage::CreateAccount => Address::CreateAccount.address(),
        WebPage::DesktopApp => DESKTOP_APP,
        _ => return,
    };
    app.open_url(address);
}

/// Does what the person asked for on the page. Returns the page they asked to go to.
fn act(app: &mut VectorcraftApp, nested: &mut DialogHost, ctx: &Context, installation: Installation, action: AccountAction) -> Option<&'static str> {
    // Its dialogs keep the page from being pressed until the person has confirmed the account.
    let saving = app.artcraft_account.sign_in.is_some();
    if saving && !matches!(action, AccountAction::Open(_) | AccountAction::AiIntegrations) {
        app.status(tl!("Your ArtCraft sign-in is being saved."));
        return None;
    }
    match action {
        AccountAction::SignIn => begin_sign_in(app, nested, ctx, false),
        AccountAction::UseAnother => {
            let (making, not_private) = crate::artcraft_generate::unfinished(app);
            if app.artcraft_account.switching.is_some() {
                return None;
            }
            if !making && not_private == 0 {
                begin_sign_in(app, nested, ctx, true);
            } else {
                let mut question = StandardPrompt::custom(tl!("Use another ArtCraft account?"));
                if making {
                    question = question.paragraph(tl!(
                        "A picture is still being made. If ArtCraft has the request, the picture will finish, and you can get it after you sign in to this account again. A request that has not gone out is stopped."
                    ));
                }
                if not_private > 0 {
                    question = question.paragraph(Env::of_root(ctx).words::<ArtCraftWords>().left_visible.clone());
                }
                let question = question
                    .button(PromptChoice::Proceed, tl!("Continue"))
                    .button(PromptChoice::Cancel, tl!("Cancel"))
                    .instance("artcraft-use-another");
                app.artcraft_account.switching = Some(nested.open(question));
            }
        }
        AccountAction::SignOut => {
            if app.artcraft_account.sign_out.is_none() {
                let running = crate::artcraft_generate::unfinished(app).0;
                let visible = crate::artcraft_generate::leaves_visible(app);
                let dialog = SignOutDialog::new(crate::os_window::name(), installation).picture_running(running).not_private(visible);
                let dialog = nested.open(dialog);
                let runtime = &mut app.artcraft_account;
                let (shown, on_list) = (runtime.shown.clone(), runtime.on_list.clone());
                runtime.sign_out = Some(SigningOut { dialog, job: None, shown, on_list, tried: None, forget: false });
            }
        }
        AccountAction::Refresh | AccountAction::TryAgain => start_reading(app, ctx, true),
        AccountAction::Open(page) => open_site(app, page),
        AccountAction::AiIntegrations => {
            if app.agents.is_some() {
                return Some(crate::agents::PAGE_TITLE);
            }
            app.status(tl!("AI Integrations is not available in this window."));
        }
        _ => {}
    }
    None
}

/// Turns ArtCraft on or off in this app, at once. Off gives up what is under way and forgets what was read; the sign-in
/// itself stays on the computer. A request for a picture that has not gone out is not sent, and pictures that were
/// started are still finished.
pub(crate) fn turn(app: &mut VectorcraftApp, ctx: &Context, on: bool) {
    app.ui.artcraft.on = on;
    app.prefs_changed = true;
    let runtime = &mut app.artcraft_account;
    runtime.sign_in = None;
    runtime.read = None;
    runtime.read_at = None;
    runtime.charged = false;
    runtime.account = None;
    runtime.login = None;
    runtime.wanted = None;
    runtime.last = None;
    runtime.failures = 0;
    runtime.unread = false;
    runtime.from_other_app = None;
    runtime.notices = AccountNotices::default();
    runtime.library = library::Shelf::default();
    if !on {
        crate::artcraft_generate::turn_off(app, ctx);
    }
}

/// Reads the sign-in when `place` opens or its window comes back to the front, at most every [`READ_AGAIN_SECS`]. A
/// pass that automation drives reads nothing.
pub(crate) fn read_when_due(app: &mut VectorcraftApp, ctx: &Context, place: Place) {
    let (pass, focused) = (ctx.cumulative_pass_nr(), ctx.input(|input| input.focused));
    let runtime = &mut app.artcraft_account;
    let seen = match place {
        Place::Page => &mut runtime.page,
        Place::Panel => &mut runtime.panel,
        Place::Library => &mut runtime.library.seen,
    };
    let opened = seen.drawn.replace(pass).is_none_or(|drawn| pass > drawn + 1);
    let was_focused = std::mem::replace(&mut seen.focused, focused);
    let back = focused && !was_focused;
    // The page offers to end it.
    if place == Place::Page && opened && !runtime.left_open.is_empty() {
        runtime.left_open_told = false;
    }
    read_if_due(app, ctx, opened || back);
    if by_person(app) && place == Place::Page && (opened || back) {
        crate::artcraft_generate::read_again(app, ctx);
    }
}

/// Reads the sign-in when it is not known yet, or when a part of the window that shows it `came_up` again after a rest.
fn read_if_due(app: &mut VectorcraftApp, ctx: &Context, came_up: bool) {
    let (person, now) = (by_person(app), ctx.input(|input| input.time));
    let runtime = &app.artcraft_account;
    let rested = runtime.read_at.is_none_or(|at| now - at >= READ_AGAIN_SECS);
    // The confirmed sign-in being saved is read when it is there.
    let saving = runtime.sign_in.is_some();
    // Reading a locked storage can make the system ask for a password, so only the person starts that again.
    let locked = matches!(runtime.account, Some(Account::Locked(_)));
    let unknown = runtime.account.is_none() && !runtime.unread;
    if person && !saving && !locked && (unknown || (rested && came_up)) {
        start_reading(app, ctx, false);
    }
}

impl VectorcraftApp {
    /// The app is quitting: gives up a sign-in under way, so that a session that arrives is ended, and waits up to
    /// `most` for that and for a sign-out that runs. Whether that changed the preferences, which then need saving again.
    #[must_use]
    pub fn finish_artcraft(&mut self, most: Duration) -> bool {
        let runtime = &mut self.artcraft_account;
        runtime.sign_in = None;
        let start = Instant::now();
        let mut known = None;
        while !runtime.finishing.is_empty()
            && let Ok(update) = runtime.updates.1.recv_timeout(most.saturating_sub(start.elapsed()))
        {
            match update.news {
                News::Over => {
                    runtime.finishing.remove(&update.job);
                }
                News::Saved(who, _) => known = Some(who.mark()),
                News::SignedOut => known = Some(String::new()),
                _ => {}
            }
        }
        if runtime.copied.is_some() {
            clear_copied_link(self);
        }
        let changed = known.filter(|known| *known != self.ui.artcraft.known);
        changed.map(|known| remember(self, known)).is_some()
    }
}

#[cfg(test)]
pub(crate) mod stand_in;
#[cfg(test)]
mod tests;
