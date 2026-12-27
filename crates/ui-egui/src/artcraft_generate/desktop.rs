//! The desktop's Generate Image panel: its state, the threads that ask ArtCraft and read and write files, and what
//! follows from their news. [`panel`] draws it and does what the person asks for.
//!
//! Every request and every use of the records runs on a thread of its own, which reports over a channel. [`tick`] takes
//! the reports once per frame, also while the panel is hidden, and a picture is placed only between edits.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime};

use craft::artcraft_account::generate::{
    Actor, Candidate, Candidates, Folders, Generator, Job, JobId, JobState, Model, NotSent, Permission, Privacy, Quote, Records, Submitted,
};
use craft::artcraft_account::{Account as Person, CancelToken, Error, ErrorKind, Secret};
use craft::artcraft_ui::{
    Account, Balance, Draft, FailedBecause, PermissionShown, Price, QuitDialog, Reach, RecordTrouble, SendDialog, SignedIn, Term, Thumbnail,
};
use craft::automation::access::Target;
use craft::ui::contract::{Politeness, announce};
use craft::ui::dialog::DialogId;
use craft::ui::runtime::windows::WindowHost;
use egui::accesskit::{Node, NodeId, Role};
use egui::{ColorImage, Context, Rect};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use vectorcraft_engine::cmd::place::PlaceRead;

use super::place::{Placing, Step};
use super::{ID, convert, place};
use crate::VectorcraftApp;
use crate::artcraft_account::{self, by_person, host};
use crate::closed_docs::By;

mod panel;

pub(crate) use panel::pump;
pub(super) use panel::show;

/// The pictures of the list that get a preview.
const PREVIEWS: usize = 60;
/// The longest side of a preview in the list, and of the picture that just finished, in pixels.
const SMALL: u32 = 160;
const LARGE: u32 = 1024;
/// How long a picture waits before it goes on after its record could not be read or written.
const RECORD_PAUSE: Duration = Duration::from_secs(10);
/// How many times a start looks at records that cannot be read or whose account changed, [`RECORD_PAUSE`] apart.
const LOOKS: u32 = 6;
/// How far up the window's access tree a control is looked for.
const DEEPEST: usize = 256;
/// The largest record the account library accepts.
const MAX_RECORD: u64 = 256 * 1024;

/// The rows of the list and what the account has saved beside them.
struct Listing {
    jobs: Vec<Job>,
    unreadable: usize,
    permission: Option<Permission>,
    low_told: Option<String>,
}

impl Listing {
    fn read(records: &Records) -> Result<Self, Error> {
        let list = records.jobs()?;
        let permission = records.permission(SystemTime::now());
        Ok(Self { jobs: list.jobs, unreadable: list.unreadable, permission, low_told: records.low_told() })
    }
}

/// What an account's records are opened with.
struct Opened {
    records: Records,
    generator: Generator,
    list: Listing,
    /// The pictures with work left.
    unfinished: Vec<JobId>,
}

/// The sign-in and the records that were opened to finish pictures while the app does not use ArtCraft.
struct Resumed {
    login: artcraft_account::Login,
    opened: Opened,
}

/// What is tried again for a finished picture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Again {
    Download,
    Private,
}

/// What the app left when it last ran, as this computer's records of the listed account tell it.
#[derive(Clone, Copy, Default)]
struct Left {
    /// A picture can be finished without the person.
    unfinished: bool,
    /// It is not known whether a picture was started.
    unsure: bool,
    /// The account or its records could not be read, or not all of them.
    unread: bool,
}

/// What a thread reports.
enum News {
    /// What the app left, and the identifier of the account it left it in; empty when that is not known.
    AtStart(String, Left),
    Opened(Box<Result<Opened, Error>>),
    /// `None` when the account of the pictures is not signed in.
    Resumed(Box<Result<Option<Resumed>, Error>>),
    /// The list after a change, and what to say when the change could not be made.
    Listed(Result<Listing, Error>, Option<&'static str>),
    Unfinished(Vec<JobId>),
    Models(Result<Vec<Model>, Error>),
    /// The number of the price that was asked for ([`Open::price_asks`]), and the answer.
    Priced(u64, Box<Result<Quote, Error>>),
    /// What came of a press of Generate, with what goes on with the picture.
    Sent(Box<(Result<Submitted, NotSent>, Following)>),
    Job(Box<Job>),
    /// Nothing is left to do for this picture without the person, or its thread gave up.
    Followed(JobId, Option<Error>),
    /// The record of a picture being finished cannot be read or written now. Its thread tries again.
    RecordStuck,
    Retried(JobId, Again, Box<Result<Job, Error>>),
    Found(JobId, Result<Candidates, Error>),
    Adopted(JobId, Box<Result<Job, Error>>),
    Preview(JobId, u32, Option<ColorImage>),
    /// The file of a picture to place, as `file.place` takes it.
    Read(JobId, Result<Value, String>),
    /// A picture to place, decoded.
    Decoded(JobId, Result<Box<PlaceRead>, String>),
    /// Whether the browser opened a picture's page.
    Browser(bool),
    /// Nothing to tell.
    Quiet,
}

/// News of the account it is about. News of an account that left is dropped.
struct Update {
    account: String,
    /// The [`Runtime::opening`] its thread started in.
    opening: u64,
    news: News,
}

/// Sends the news of one thread to the interface thread.
struct Reporter {
    account: String,
    opening: u64,
    updates: Sender<Update>,
    ctx: Context,
}

impl Reporter {
    fn send(&self, news: News) {
        // Without a receiver the app is gone, and nobody is left to tell.
        let _ = self.updates.send(Update { account: self.account.clone(), opening: self.opening, news });
        self.ctx.request_repaint();
    }
}

/// Sends the last news of a thread when it goes, also after a panic and when the thread did not start.
struct Last {
    reporter: Reporter,
    news: Option<News>,
}

impl Drop for Last {
    fn drop(&mut self) {
        if let Some(news) = self.news.take() {
            self.reporter.send(news);
        }
    }
}

/// What goes on with a picture that was started.
#[derive(Clone)]
struct Following {
    generator: Generator,
    /// Cancelled when the account changes.
    work: CancelToken,
}

/// The thread that finishes a picture.
struct Worker {
    /// The [`Following::work`] it runs with. Cancelled once its account or session was left.
    work: CancelToken,
    /// Whether a save failure was reported during its work.
    told: bool,
}

/// The question about a request whose answer did not arrive.
struct Asking {
    id: JobId,
    looking: bool,
    /// The last search came to an end.
    searched: bool,
    /// The last search failed because ArtCraft did not answer it.
    service_failed: bool,
    /// The credits before the request, once they are known.
    was: Option<u64>,
    now: Option<u64>,
    found: Vec<Candidate>,
}

impl Asking {
    /// The search failed before the credits were known, so the panel cannot show the question: it is made again.
    fn is_lost(&self) -> bool {
        !self.looking && !self.searched && self.was.is_none()
    }
}

/// How far a reading that is made once is.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Asked {
    #[default]
    No,
    Running,
    Failed,
    Done,
}

/// The records and the generator of the signed-in account. It stays while ArtCraft is turned off, so that the pictures that
/// were paid for are finished and told of.
struct Open {
    account: String,
    records: Records,
    following: Following,
    /// Cancelled when the account or this state goes, and when ArtCraft is turned off.
    reads: CancelToken,
    models: Vec<Model>,
    models_read: Asked,
    quote: Option<Quote>,
    price: Price,
    /// How many prices were asked for.
    price_asks: u64,
    /// The number of the price that is asked for now.
    pricing: Option<u64>,
    /// The price the person pressed, which is not the price any more.
    price_was: Option<u64>,
    list: Listing,
    /// How many threads read the list now.
    readings: usize,
    /// The list that is being read can be older than `list`, so it is read once more.
    stale: bool,
    /// What is tried again now.
    again: BTreeMap<JobId, Again>,
    /// The picture whose address the app does not know, so it was not downloaded.
    unknown_address: Option<JobId>,
    question: Option<Asking>,
    /// The previews by picture; `None` for one that is being read or cannot be shown.
    previews: BTreeMap<JobId, Option<Thumbnail>>,
    /// The picture that just finished, larger.
    large: Option<(JobId, Option<Thumbnail>)>,
    /// A preview is being read.
    previewing: bool,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.reads.cancel();
    }
}

impl Open {
    fn job(&self, id: &JobId) -> Option<&Job> {
        self.list.jobs.iter().find(|job| job.id == *id)
    }

    /// Gives up every reading and what only the panel shows. The list and the work on the pictures stay.
    fn rest(&mut self) {
        self.reads.cancel();
        self.reads = CancelToken::new();
        self.models.clear();
        self.models_read = Asked::No;
        self.price = Price::None;
        (self.quote, self.pricing, self.price_was) = (None, None, None);
        (self.readings, self.stale) = (0, false);
        (self.question, self.large) = (None, None);
        self.previewing = false;
    }
}

/// What stands at the top of the panel.
#[derive(Clone, PartialEq, Eq)]
enum Front {
    /// The form alone.
    Form,
    /// The request is checked and sent.
    Sending,
    Job(JobId),
    Failed(FailedBecause, Option<u64>),
}

/// The open question of the panel or of Quit.
enum Question {
    /// Whether this description may be sent for this price.
    Send {
        quote: Quote,
        description: String,
    },
    StopWaiting(JobId),
    NewTry(JobId),
    /// Whether to quit now, and who asked to.
    Quit(By),
}

/// The state of the Generate Image panel.
pub struct Runtime {
    updates: (Sender<Update>, Receiver<Update>),
    /// When the next look for what the app left is due, on the app's clock ([`VectorcraftApp::now`]), which goes on in a hidden
    /// window. `None` while one runs and after the last.
    next_look: Option<f64>,
    /// How many looks were made.
    looks: u32,
    /// The person was told that the app could not check for unfinished pictures.
    looks_told: bool,
    /// The accounts whose unanswered pictures a look reported, and whether ArtCraft was on then.
    unsure_told: BTreeSet<(String, bool)>,
    /// The account with a picture without an answer that a look found while the account was not signed in.
    untold: Option<String>,
    /// The account whose records are open or being opened, and its session.
    key: Option<(String, Secret)>,
    /// How many times an account was left or ArtCraft was turned off, so that news from before the last time can be told
    /// apart.
    opening: u64,
    open: Option<Open>,
    /// Cancelled when the account changes. Turning ArtCraft off leaves it alone.
    work: CancelToken,
    /// Stops an unsent request when the account changes, a sign-out starts, ArtCraft is turned off, or permission is revoked.
    unsent: CancelToken,
    /// The pictures being finished.
    following: BTreeMap<JobId, Worker>,
    /// The requests under way.
    sending: u32,
    front: Front,
    draft: Draft,
    trouble: Option<RecordTrouble>,
    reach: Reach,
    /// The person asked to reach ArtCraft again.
    reconnecting: bool,
    /// The credits the picture used that finished last, and those that were left once they were read, until the person
    /// dismisses it or starts another one.
    used: Option<(u64, Option<u64>)>,
    /// The notice that the credits are low is shown.
    low_shown: bool,
    question: Option<(DialogId, Question)>,
    placing: Option<Placing>,
    /// A picture of the account that left may be visible to other people.
    left_visible: bool,
    /// How the panel was last drawn.
    drawn: Option<Drawn>,
}

struct Drawn {
    pass: u64,
    /// Where in the main window; nothing in another one. A dialog or another panel can lie over it.
    place: Rect,
    /// The [`egui::Ui`] that holds every control of the panel.
    body: egui::Id,
    /// Whether its window had the focus.
    focused: bool,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            updates: channel(),
            next_look: Some(0.0),
            looks: 0,
            looks_told: false,
            unsure_told: BTreeSet::new(),
            untold: None,
            key: None,
            opening: 0,
            open: None,
            work: CancelToken::new(),
            unsent: CancelToken::new(),
            following: BTreeMap::new(),
            sending: 0,
            front: Front::Form,
            draft: Draft::default(),
            trouble: None,
            reach: Reach::Online,
            reconnecting: false,
            used: None,
            low_shown: false,
            question: None,
            placing: None,
            left_visible: false,
            drawn: None,
        }
    }
}

impl Runtime {
    /// Stops a request that has not gone out. One that has gone out goes on, since only its answer tells what was spent.
    pub(crate) fn stop_unsent(&mut self) {
        self.unsent.cancel();
        self.unsent = CancelToken::new();
    }

    /// Has the next frame look for what the app left.
    fn look_now(&mut self, ctx: &Context) {
        self.next_look = Some(0.0);
        ctx.request_repaint();
    }

    /// Runs `work` on a thread of its own and reports what it gives, or `lost` when it does not come to its end.
    fn start(&self, ctx: &Context, account: &str, lost: News, work: impl FnOnce(&Reporter) -> News + Send + 'static) {
        let reporter = Reporter { account: account.to_owned(), opening: self.opening, updates: self.updates.0.clone(), ctx: ctx.clone() };
        let mut last = Last { reporter, news: Some(lost) };
        let run = move || {
            let news = work(&last.reporter);
            last.news.replace(news);
        };
        // A thread that can't start drops its work, and `last` then reports it lost.
        let _ = std::thread::Builder::new().name("artcraft-generate".to_owned()).spawn(run);
    }

    /// Finishes the picture `id`: waits for it, has it made private and saves it.
    fn follow(&mut self, ctx: &Context, account: &str, with: &Following, id: JobId) {
        if with.work.is_cancelled() || self.following.contains_key(&id) {
            return;
        }
        self.following.insert(id.clone(), Worker { work: with.work.clone(), told: false });
        let with = with.clone();
        self.start(ctx, account, News::Followed(id.clone(), Some(lost())), move |report| {
            let mut told = false;
            loop {
                let result = with.generator.follow(&id, &with.work, &mut |job| report.send(News::Job(Box::new(job.clone()))));
                match result {
                    // The picture is paid for, so it goes on once its record can be used again.
                    Err(error) if error.kind == ErrorKind::Storage && !with.work.is_cancelled() => {
                        if !std::mem::replace(&mut told, true) {
                            report.send(News::RecordStuck);
                        }
                        with.work.wait(RECORD_PAUSE);
                    }
                    result => return News::Followed(id, result.err()),
                }
            }
        });
    }
}

/// An error in place of the answer of a thread that did not come to its end.
fn lost() -> Error {
    Error::new(ErrorKind::Internal, "the work stopped unexpectedly")
}

/// Runs `work` for the open account. Nothing without one.
fn start(app: &VectorcraftApp, ctx: &Context, lost: News, work: impl FnOnce(&Reporter, &Following, &Records) -> News + Send + 'static) {
    let runtime = &app.artcraft_generate;
    let Some(open) = &runtime.open else { return };
    let (with, records) = (open.following.clone(), open.records.clone());
    runtime.start(ctx, &open.account, lost, move |report| work(report, &with, &records));
}

/// Changes the records and reads the list again. `failed` is what to say when the change could not be made.
fn change(app: &mut VectorcraftApp, ctx: &Context, failed: &'static str, work: impl FnOnce(&Records) -> Result<(), Error> + Send + 'static) {
    list_after(app, ctx, Some(failed), |_, _, records| work(records));
}

/// Does `work` and reads the list again. `failed` is what to say when `work` fails.
fn list_after(
    app: &mut VectorcraftApp,
    ctx: &Context,
    failed: Option<&'static str>,
    work: impl FnOnce(&Reporter, &Following, &Records) -> Result<(), Error> + Send + 'static,
) {
    let Some(open) = &mut app.artcraft_generate.open else { return };
    // Two readings can arrive in another order than they were made.
    open.stale = open.readings > 0;
    open.readings += 1;
    start(app, ctx, News::Listed(Err(lost()), failed), move |report, with, records| {
        let said = work(report, with, records).err().and(failed);
        News::Listed(Listing::read(records), said)
    });
}

/// Reads the list again and starts no work.
fn read_rows(app: &mut VectorcraftApp, ctx: &Context) {
    list_after(app, ctx, None, |_, _, _| Ok(()));
}

/// Reads the list again, and goes on with the pictures that nobody works on.
fn read_list(app: &mut VectorcraftApp, ctx: &Context) {
    list_after(app, ctx, None, |report, with, _| {
        report.send(News::Unfinished(with.generator.unfinished().unwrap_or_default()));
        Ok(())
    });
}

/// Once per frame, also while the panel is hidden.
pub(crate) fn tick(app: &mut VectorcraftApp, ctx: &Context) {
    // The status line tells the host to close the window, so nothing else is said there.
    if app.quits() {
        return;
    }
    look_at_start(app, ctx);
    follow_login(app, ctx);
    while let Ok(update) = app.artcraft_generate.updates.1.try_recv() {
        take(app, ctx, update);
    }
    place_when_free(app, ctx);
}

/// Looks whether the app left a picture unfinished, also while ArtCraft is turned off. Only then the sign-in is read without
/// the person opening the panel or the account page. Nobody signed in means nothing is read or sent.
fn look_at_start(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(due) = app.artcraft_generate.next_look else { return };
    let Some(host) = app.services.artcraft.clone() else { return };
    let rest = due - app.now();
    if rest > 0.0 {
        ctx.request_repaint_after(Duration::from_secs_f64(rest));
        return;
    }
    let runtime = &mut app.artcraft_generate;
    runtime.next_look = None;
    runtime.looks += 1;
    let Some(folders) = host.folders else { return };
    let unread = Left { unread: true, ..Left::default() };
    runtime.start(ctx, "", News::AtStart(String::new(), unread), move |_| {
        let (id, name) = match host.store.listed() {
            Ok(Some(listed)) => (listed.id, listed.name),
            Ok(None) => return News::AtStart(String::new(), Left::default()),
            Err(_) => return News::AtStart(String::new(), unread),
        };
        let look = || {
            let records = Records::open(&folders, &Person::new(id.clone(), name))?;
            let list = records.jobs()?;
            // Those whose row the person removed are not in the list.
            let unfinished = !records.unfinished()?.is_empty();
            Ok::<_, Error>(Left { unfinished, unsure: list.jobs.iter().any(is_unsure), unread: list.unreadable > 0 })
        };
        let left = look().unwrap_or(unread);
        News::AtStart(id, left)
    });
}

/// Goes on with what the app left in the account `id`. The question about a picture waits for the person, so the sign-in is
/// not read for it, and while that account is not signed in it is told once its records are opened. What could not be read
/// is looked at again a few times.
fn take_left(app: &mut VectorcraftApp, ctx: &Context, id: &str, left: Left) {
    if left.unsure {
        if app.artcraft_account.is_not(id) {
            app.artcraft_generate.untold = Some(id.to_owned());
        } else if app.artcraft_generate.unsure_told.insert((id.to_owned(), app.ui.artcraft.on)) {
            // While the panel shows, its list has the last word.
            if tell_unsure(app, ctx) {
                app.artcraft_generate.untold.take_if(|untold| untold == id);
            }
        }
    }
    if left.unread {
        look_later(app, ctx);
    }
    let is_known = app.artcraft_account.account.is_some();
    // The account's records did not open. Without the key, [`follow_login`] opens them again.
    let runtime = &mut app.artcraft_generate;
    if left.unfinished && is_known && runtime.open.is_none() && runtime.trouble.is_some() {
        runtime.key = None;
    }
    // The account was opened without the rows that could not be read then. Without ArtCraft, [`resume`] reads the list of
    // unfinished pictures.
    if (is_known || !left.unfinished) && open_of(app, id).is_some_and(|open| open.list.unreadable > 0) {
        read_list(app, ctx);
    }
    if left.unfinished && !is_known {
        if host(app).is_some() {
            artcraft_account::start_reading(app, ctx, false);
        } else {
            resume(app, ctx, id.to_owned());
        }
    }
}

/// Opens or rereads the records of `id` to finish its pictures while the app does not use ArtCraft. The account stays
/// unread, and nothing but the work on those pictures is asked for.
fn resume(app: &mut VectorcraftApp, ctx: &Context, id: String) {
    let mut open_with = None;
    if let Some((account, secret)) = &app.artcraft_generate.key {
        if account == &id {
            // The pictures go on with that session unless another Craft app has saved a newer one.
            open_with = Some(secret.clone());
            read_list(app, ctx);
        } else if finishing(app) != 0 {
            look_later(app, ctx);
            return;
        } else {
            leave(app, ctx, false);
        }
    }
    look_for_saved(app, ctx, id, open_with);
}

/// Opens the records of `id` with the saved sign-in, unless they are open with that session, which is `open_with`.
fn look_for_saved(app: &VectorcraftApp, ctx: &Context, id: String, open_with: Option<Secret>) {
    let Some(host) = app.services.artcraft.clone() else { return };
    let Some(folders) = host.folders.clone() else { return };
    let failed = News::Resumed(Box::new(Err(lost())));
    app.artcraft_generate.start(ctx, "", failed, move |_| News::Resumed(Box::new(open_saved(&host, &folders, &id, open_with.as_ref()))));
}

/// Opens the records of the account `id` with the saved sign-in. `None` when that account is not signed in, or when its
/// records are open with the saved session, which is `open_with`.
fn open_saved(host: &artcraft_account::ArtCraftHost, folders: &Folders, id: &str, open_with: Option<&Secret>) -> Result<Option<Resumed>, Error> {
    let is_wanted = |login: &artcraft_account::Login| login.person.id == id && open_with != Some(&login.secret);
    let Some(login) = artcraft_account::saved_login(host)?.filter(is_wanted) else { return Ok(None) };
    let opened = open(host, folders, &login)?;
    Ok(Some(Resumed { login, opened }))
}

/// Takes the saved records only if the request is still current. A stale result is handled like a failed read.
fn take_resumed(app: &mut VectorcraftApp, ctx: &Context, resumed: Result<Option<Resumed>, Error>, is_current: bool) {
    let resumed = if is_current { resumed } else { Err(lost()) };
    if let Some((account, secret)) = &app.artcraft_generate.key {
        let is_newer = |resumed: &Resumed| resumed.login.person.id == *account && resumed.login.secret != *secret;
        // The records can also have been opened since, by the reading of an app that uses ArtCraft again.
        if app.ui.artcraft.on || !is_current {
            return;
        }
        if resumed.is_err() {
            look_later(app, ctx);
            return;
        }
        if !matches!(&resumed, Ok(Some(resumed)) if is_newer(resumed)) {
            return;
        }
        leave(app, ctx, false);
    }
    match resumed {
        Ok(Some(Resumed { login, opened })) => {
            let id = login.person.id;
            if !app.artcraft_account.is_not(&id) {
                app.artcraft_generate.key = Some((id.clone(), login.secret));
                if opened.list.unreadable > 0 {
                    look_later(app, ctx);
                }
                take_opened(app, ctx, id, Ok(opened));
            }
        }
        Err(_) if host(app).is_some() => artcraft_account::start_reading(app, ctx, false),
        // If the sign-in changed, the next look uses the account that is there then.
        Ok(None) | Err(_) => look_later(app, ctx),
    }
}

/// Plans a later look unless one is planned.
fn look_if_unscheduled(app: &mut VectorcraftApp, ctx: &Context) {
    if app.artcraft_generate.next_look.is_none() {
        look_later(app, ctx);
    }
}

/// Schedules another check or tells the person when the checks run out with ArtCraft off.
fn look_later(app: &mut VectorcraftApp, ctx: &Context) {
    let now = app.now();
    let runtime = &mut app.artcraft_generate;
    if runtime.looks < LOOKS {
        runtime.next_look = Some(now + RECORD_PAUSE.as_secs_f64());
        ctx.request_repaint_after(RECORD_PAUSE);
    } else if !app.ui.artcraft.on && !runtime.looks_told {
        runtime.looks_told = true;
        tell(app, ctx, tl!("The app could not check for unfinished pictures. Turn on ArtCraft in Preferences to see more.").to_owned());
    }
}

/// Tells of a picture that the app gave up while it does not use ArtCraft. Otherwise the panel shows why.
fn tell_not_finished(app: &mut VectorcraftApp, ctx: &Context) {
    if host(app).is_none() {
        tell_when_hidden(app, ctx, tl!("The app could not finish a picture. Turn on ArtCraft in Preferences to see more.").to_owned());
    }
}

/// It is not known whether the picture was started.
fn is_unsure(job: &Job) -> bool {
    job.state == JobState::Unsure
}

/// The picture is made, and the app has not made it private yet.
fn is_not_private(job: &Job) -> bool {
    let made = matches!(job.state, JobState::Finished { .. } | JobState::Ready { .. } | JobState::FileMissing { .. });
    made && job.private == Privacy::NotYet
}

/// The picture is made, and other people may still see it, also because marking it private did not work.
fn is_visible(job: &Job) -> bool {
    is_not_private(job) || job.private == Privacy::Failed
}

/// Opens the records of the account that is signed in now, and leaves those of the one before.
fn follow_login(app: &mut VectorcraftApp, ctx: &Context) {
    let login = app.artcraft_account.login.as_ref();
    let key = app.artcraft_generate.key.as_ref();
    let same = match (login, key) {
        (Some(login), Some((id, secret))) => login.person.id == *id && login.secret == *secret,
        // Until a reading tells who is signed in, as after ArtCraft was turned off, the pictures of the account go on.
        (None, Some((id, _))) => !app.artcraft_account.is_not(id),
        (None, None) => true,
        (Some(_), None) => false,
    };
    if same {
        return;
    }
    let login = login.cloned();
    leave(app, ctx, login.is_none());
    let (Some(host), Some(login)) = (host(app), login) else { return };
    let runtime = &mut app.artcraft_generate;
    runtime.left_visible = false;
    let (id, secret) = (login.person.id.clone(), login.secret.clone());
    runtime.key = Some((id.clone(), secret));
    let Some(folders) = host.folders.clone() else {
        runtime.trouble = Some(RecordTrouble::NoFolder);
        return;
    };
    let failed = News::Opened(Box::new(Err(lost())));
    runtime.start(ctx, &id, failed, move |_| News::Opened(Box::new(open(&host, &folders, &login))));
}

fn open(host: &artcraft_account::ArtCraftHost, folders: &Folders, login: &artcraft_account::Login) -> Result<Opened, Error> {
    let records = Records::open(folders, &login.person)?;
    let generator = host.account.generator(&login.session, &records);
    let list = Listing::read(&records)?;
    let unfinished = generator.unfinished()?;
    Ok(Opened { records, generator, list, unfinished })
}

/// Turns the panel off with ArtCraft: closes it and its question, and stops a request that has not gone out. The pictures
/// that were paid for are still finished and told of. The description stays.
pub(crate) fn turn_off(app: &mut VectorcraftApp, ctx: &Context) {
    close_question(app, ctx);
    let runtime = &mut app.artcraft_generate;
    runtime.stop_unsent();
    runtime.reach = Reach::Online;
    runtime.reconnecting = false;
    runtime.placing = None;
    let had_trouble = runtime.trouble.take().is_some();
    if let Some(open) = &mut runtime.open {
        open.rest();
        runtime.opening += 1;
        // It takes the place of a reading that was given up.
        read_list(app, ctx);
    } else {
        if had_trouble {
            runtime.key = None;
        }
        if runtime.key.is_none() {
            // The reading of the sign-in ended, and it can have been for a picture that a start found.
            runtime.look_now(ctx);
        }
    }
    close_panel(app);
}

/// Forgets the open account and closes the question about it. The description stays, and so does a request that has gone
/// out.
fn leave(app: &mut VectorcraftApp, ctx: &Context, signed_out: bool) {
    close_question(app, ctx);
    let runtime = &mut app.artcraft_generate;
    runtime.stop_unsent();
    runtime.work.cancel();
    runtime.work = CancelToken::new();
    let gone = runtime.open.take();
    if signed_out {
        runtime.left_visible = gone.is_some_and(|open| open.list.jobs.iter().any(is_visible));
    }
    runtime.key = None;
    runtime.opening += 1;
    runtime.front = Front::Form;
    runtime.trouble = None;
    runtime.reach = Reach::Online;
    runtime.reconnecting = false;
    runtime.used = None;
    runtime.low_shown = false;
    runtime.placing = None;
}

/// The open account, when `account` is its identifier.
fn open_of<'a>(app: &'a mut VectorcraftApp, account: &str) -> Option<&'a mut Open> {
    app.artcraft_generate.open.as_mut().filter(|open| open.account == account)
}

/// Takes one report of a thread.
fn take(app: &mut VectorcraftApp, ctx: &Context, Update { account, opening, news }: Update) {
    let is_current = opening == app.artcraft_generate.opening;
    match news {
        News::AtStart(id, left) => take_left(app, ctx, &id, left),
        News::Opened(opened) => {
            if is_current {
                take_opened(app, ctx, account, *opened);
            }
        }
        News::Resumed(resumed) => take_resumed(app, ctx, *resumed, is_current),
        News::Followed(id, error) => {
            let worker = app.artcraft_generate.following.remove(&id);
            let (told, was_left) = worker.map_or((true, false), |worker| (worker.told, worker.work.is_cancelled()));
            let is_off = !app.ui.artcraft.on;
            let Some(open) = open_of(app, &account) else { return };
            if let Some(error) = error {
                if was_left || error.kind == ErrorKind::Cancelled {
                    // The account left and came back, or got a newer session, while this thread was still stopping. Its
                    // error is about the session before, and the picture goes on with the one that is open.
                    read_list(app, ctx);
                } else {
                    note_error(app, ctx, &error);
                    if error.kind == ErrorKind::Internal && host(app).is_some() {
                        tell(app, ctx, tl!("The app stopped working on a picture. Quit and open the app again to finish it.").to_owned());
                    } else {
                        tell_not_finished(app, ctx);
                    }
                    // The row can have changed on the disk. Nobody works on the picture until the next look at the list.
                    read_rows(app, ctx);
                    // Another Craft app can have signed in to the account again.
                    if is_off
                        && convert::signed_out(&error)
                        && let Some((id, secret)) = app.artcraft_generate.key.clone()
                    {
                        look_for_saved(app, ctx, id, Some(secret));
                    }
                }
            } else if is_off && !told && open.job(&id).is_some_and(|job| matches!(job.state, JobState::Finished { why: Some(_) })) {
                tell_not_saved(app, ctx);
            }
        }
        News::Sent(sent) => {
            let (result, with) = *sent;
            app.artcraft_generate.sending = app.artcraft_generate.sending.saturating_sub(1);
            if let Ok(Submitted::Started(job)) = &result {
                app.artcraft_generate.follow(ctx, &account, &with, job.id.clone());
            }
            let nothing_spent = match &result {
                // [`lost`]: the thread stopped, and the list tells whether the request had gone out.
                Err(NotSent::Unreachable(error)) => error.kind != ErrorKind::Internal,
                Err(_) | Ok(Submitted::NotEnoughCredits | Submitted::SignInEnded) => true,
                Ok(_) => false,
            };
            let shown = crate::panel_docking::panel_body_shown(app, ID) && shown_open(app).is_some_and(|open| open.account == account);
            let seen = shown && !matches!(result, Err(NotSent::Cancelled));
            let sets = app.ui.status_sets;
            if open_of(app, &account).is_some() {
                take_sent(app, ctx, result);
            } else if matches!(result, Ok(Submitted::Unsure(_))) {
                app.artcraft_generate.untold = Some(account);
            }
            // The panel says why only while it is visible and shows the account that the request was for. A reason that the
            // status bar already gives stays.
            if nothing_spent && !seen {
                let is_told = app.ui.status_sets != sets;
                let text = if is_told { app.ui.status.clone() } else { tl!("The picture was not started, and no credits were used.").to_owned() };
                tell(app, ctx, text);
            }
        }
        news => {
            if open_of(app, &account).is_none() {
                return;
            }
            // The work on a picture goes on when its account is opened again, and so does what the person asked for.
            if is_current || matches!(news, News::Job(_) | News::RecordStuck | News::Retried(..) | News::Adopted(..) | News::Browser(_)) {
                take_open(app, ctx, &account, news);
            } else {
                take_late(app, ctx, news);
            }
        }
    }
}

/// Takes news from before the account was opened again. It is older than what is shown now, and what its thread changed is
/// read from the records.
fn take_late(app: &mut VectorcraftApp, ctx: &Context, news: News) {
    if let News::Listed(_, said) = news {
        if let Some(said) = said {
            app.status(crate::i18n::t(said));
        }
        read_list(app, ctx);
    }
}

fn take_opened(app: &mut VectorcraftApp, ctx: &Context, account: String, opened: Result<Opened, Error>) {
    let is_off = host(app).is_none();
    let runtime = &mut app.artcraft_generate;
    let opened = match opened {
        Ok(opened) => opened,
        Err(_) if is_off => {
            // Nobody sees the panel, so a new look finds out whether a picture is left and tells of it.
            runtime.key = None;
            runtime.look_now(ctx);
            return;
        }
        Err(error) => {
            runtime.trouble = Some(convert::trouble(&error));
            // The panel shows why and can try again. With the panel closed, a later look opens the records again.
            if !crate::panel_docking::panel_body_shown(app, ID) {
                look_later(app, ctx);
            }
            return;
        }
    };
    runtime.open = Some(Open {
        account,
        records: opened.records,
        following: Following { generator: opened.generator, work: runtime.work.clone() },
        reads: CancelToken::new(),
        models: Vec::new(),
        models_read: Asked::No,
        quote: None,
        price: Price::None,
        price_asks: 0,
        pricing: None,
        price_was: None,
        list: opened.list,
        readings: 0,
        stale: false,
        again: BTreeMap::new(),
        unknown_address: None,
        question: None,
        previews: BTreeMap::new(),
        large: None,
        previewing: false,
    });
    if runtime.open.as_ref().map(|open| &open.account) == runtime.untold.as_ref() {
        // The looks of the start can be used up, and the picture that waits gets its own.
        runtime.looks = 0;
    }
    tell_untold(app, ctx);
    follow_all(app, ctx, opened.unfinished);
    settle_front(app, ctx);
}

/// Tells of the picture without an answer that waited for the open account. It waits on while the list may lack its row,
/// and a later look has the list read again.
fn tell_untold(app: &mut VectorcraftApp, ctx: &Context) {
    let runtime = &mut app.artcraft_generate;
    let Some(open) = &runtime.open else { return };
    if runtime.untold.as_ref() != Some(&open.account) {
        return;
    }
    let is_listed = open.list.jobs.iter().any(is_unsure);
    if is_listed || open.list.unreadable == 0 {
        runtime.untold = None;
    } else {
        look_if_unscheduled(app, ctx);
        return;
    }
    if is_listed {
        runtime.unsure_told.insert((open.account.clone(), app.ui.artcraft.on));
        tell_unsure(app, ctx);
    }
}

/// Finishes the pictures `left` that nobody works on.
fn follow_all(app: &mut VectorcraftApp, ctx: &Context, left: Vec<JobId>) {
    let runtime = &mut app.artcraft_generate;
    let Some((account, with)) = runtime.open.as_ref().map(|open| (open.account.clone(), open.following.clone())) else { return };
    for id in left {
        runtime.follow(ctx, &account, &with, id);
    }
}

/// Takes news that is about the open account.
fn take_open(app: &mut VectorcraftApp, ctx: &Context, account: &str, news: News) {
    match news {
        News::Listed(list, said) => {
            if let Some(said) = said.or(list.is_err().then_some(tl_later!("The list of pictures could not be read."))) {
                app.status(crate::i18n::t(said));
            }
            let Some(open) = open_of(app, account) else { return };
            open.readings = open.readings.saturating_sub(1);
            match (open.readings, open.stale, list) {
                (0, true, _) => read_rows(app, ctx),
                (0, false, Ok(list)) => take_list(app, ctx, list),
                (0, false, Err(_)) if open.list.unreadable > 0 || app.artcraft_generate.untold.as_deref() == Some(account) => {
                    look_if_unscheduled(app, ctx);
                }
                _ => {}
            }
        }
        News::RecordStuck => {
            app.status(tl!("The record of a picture could not be saved, so the picture is not finished yet. The app keeps trying."));
        }
        News::Unfinished(left) => follow_all(app, ctx, left),
        News::Models(models) => take_models(app, ctx, models),
        News::Priced(asked, quote) => take_price(app, ctx, asked, *quote),
        News::Job(job) => take_job(app, ctx, *job),
        News::Retried(id, again, result) => take_retried(app, ctx, &id, again, *result),
        News::Found(id, found) => take_found(app, ctx, &id, found),
        News::Adopted(id, adopted) => match *adopted {
            Ok(job) => {
                take_job(app, ctx, job);
                follow_all(app, ctx, vec![id]);
            }
            Err(error) => {
                note_error(app, ctx, &error);
                app.status(tl!("The picture could not be taken over. Check again, and choose it once more."));
            }
        },
        News::Preview(id, side, image) => {
            let picture = image.map(|image| Thumbnail::new(ctx.load_texture("generated picture", image, egui::TextureOptions::LINEAR)));
            let Some(open) = open_of(app, account) else { return };
            open.previewing = false;
            if side == LARGE {
                if let Some((_, large)) = open.large.as_mut().filter(|(large, _)| *large == id) {
                    *large = picture;
                }
            } else {
                open.previews.insert(id, picture);
            }
        }
        News::Read(id, read) => go_on_placing(app, &id, Step::Read(read)),
        News::Decoded(id, picture) => go_on_placing(app, &id, Step::Decoded(picture)),
        News::Browser(opened) => {
            if !opened {
                app.status(tl!("The browser did not open."));
            }
        }
        // [`take`] has the others.
        News::Quiet | News::AtStart(..) | News::Opened(..) | News::Resumed(_) | News::Sent(_) | News::Followed(..) => {}
    }
}

/// What an error means for the account and the connection.
fn note_error(app: &mut VectorcraftApp, ctx: &Context, error: &Error) {
    if convert::signed_out(error) {
        artcraft_account::read_anew(app, ctx);
    } else if convert::out_of_reach(error) {
        app.artcraft_generate.reach = Reach::NotResponding;
        if std::mem::take(&mut app.artcraft_generate.reconnecting) {
            app.artcraft_account.notices.still_out_of_reach();
        }
    }
}

/// ArtCraft answered.
fn note_answer(app: &mut VectorcraftApp) {
    app.artcraft_generate.reach = Reach::Online;
    app.artcraft_generate.reconnecting = false;
}

fn take_list(app: &mut VectorcraftApp, ctx: &Context, mut list: Listing) {
    let Some(open) = &mut app.artcraft_generate.open else { return };
    // How far a picture is stands in no record.
    for job in &mut list.jobs {
        if let (JobState::Making { percent }, Some(JobState::Making { percent: known })) = (&mut job.state, open.job(&job.id).map(|job| &job.state)) {
            *percent = percent.or(*known);
        }
    }
    open.previews.retain(|id, _| list.jobs.iter().take(PREVIEWS).any(|job| job.id == *id && matches!(job.state, JobState::Ready { .. })));
    // Another window can have finished a picture.
    let known: Vec<_> = list.jobs.iter().filter_map(|job| Some((Known::of(open.job(&job.id)?), job.clone()))).collect();
    open.list = list;
    for (before, job) in known {
        tell_done(app, ctx, &before, &job);
    }
    tell_untold(app, ctx);
    settle_front(app, ctx);
}

/// Shows the picture that waits for ArtCraft or for the person, when the panel shows none, and leaves one that is gone.
fn settle_front(app: &mut VectorcraftApp, ctx: &Context) {
    let runtime = &mut app.artcraft_generate;
    let Some(open) = &runtime.open else { return };
    if let Front::Job(id) = &runtime.front
        && open.job(id).is_none()
    {
        runtime.front = Front::Form;
    }
    if runtime.front == Front::Form {
        let waits = |job: &&Job| match &job.state {
            JobState::Unsure => true,
            JobState::Sending | JobState::Making { .. } | JobState::Finished { why: None } => job.waiting,
            _ => false,
        };
        if let Some(job) = open.list.jobs.iter().find(waits) {
            runtime.front = Front::Job(job.id.clone());
        }
    }
    let unsure = |id: &&JobId| open.job(id).is_some_and(is_unsure);
    let unasked = |id: &&JobId| open.question.as_ref().is_none_or(|question| question.id != **id || question.is_lost());
    let front = if let Front::Job(id) = &runtime.front { Some(id) } else { None };
    if let Some(id) = front.filter(unsure).filter(unasked).cloned() {
        look_for(app, ctx, id, None);
    }
}

/// Whether the panel may ask ArtCraft for something: ArtCraft is on, and the open account is the one that is signed in and
/// shown. After ArtCraft was turned on again that is not known until the sign-in was read.
fn may_ask(app: &VectorcraftApp) -> bool {
    shown_open(app).zip(app.artcraft_account.login.as_ref()).is_some_and(|(open, login)| open.account == login.person.id)
}

/// The open records of the account on screen.
fn shown_open(app: &VectorcraftApp) -> Option<&Open> {
    let open = app.artcraft_generate.open.as_ref()?;
    (host(app).is_some() && app.artcraft_account.shows(&open.account)).then_some(open)
}

/// Looks in the account for the picture of the open question. `was` is the balance before the request, when it is known.
/// Asks for nothing while the panel may not ([`may_ask`]).
fn look_for(app: &mut VectorcraftApp, ctx: &Context, id: JobId, was: Option<u64>) {
    if !may_ask(app) {
        return;
    }
    let Some(open) = &mut app.artcraft_generate.open else { return };
    let question = open.question.take().filter(|question| question.id == id);
    let mut question = question.unwrap_or_else(|| Asking {
        id: id.clone(),
        looking: false,
        searched: false,
        service_failed: false,
        was,
        now: None,
        found: Vec::new(),
    });
    if question.looking {
        open.question = Some(question);
        return;
    }
    question.looking = true;
    question.searched = false;
    question.service_failed = false;
    open.question = Some(question);
    let reads = open.reads.clone();
    start(app, ctx, News::Found(id.clone(), Err(lost())), move |_, with, _| {
        let found = with.generator.candidates(&id, &reads);
        News::Found(id, found)
    });
}

fn take_found(app: &mut VectorcraftApp, ctx: &Context, id: &JobId, found: Result<Candidates, Error>) {
    let Some(question) = app.artcraft_generate.open.as_mut().and_then(|open| open.question.as_mut()).filter(|question| question.id == *id) else {
        return;
    };
    question.looking = false;
    match found {
        Ok(found) => {
            question.searched = true;
            question.was = Some(found.balance_was);
            question.now = found.balance_now;
            question.found = found.found;
            note_answer(app);
        }
        Err(error) => {
            question.service_failed = matches!(error.kind, ErrorKind::Network | ErrorKind::Provider | ErrorKind::RateLimited);
            if question.service_failed || convert::signed_out(&error) {
                note_error(app, ctx, &error);
            } else if error.kind != ErrorKind::Cancelled && question.is_lost() {
                app.status(tl!("The app could not look for your picture. Choose Answer the Question... in Recent Pictures to try again."));
            }
        }
    }
}

/// Reads the models once, for the person who looks at the panel.
fn read_models(app: &mut VectorcraftApp, ctx: &Context) {
    if !may_ask(app) {
        return;
    }
    let Some(open) = &mut app.artcraft_generate.open else { return };
    if open.models_read == Asked::Running {
        return;
    }
    open.models_read = Asked::Running;
    let reads = open.reads.clone();
    start(app, ctx, News::Models(Err(lost())), move |_, with, _| News::Models(with.generator.models(&reads)));
}

fn take_models(app: &mut VectorcraftApp, ctx: &Context, models: Result<Vec<Model>, Error>) {
    let runtime = &mut app.artcraft_generate;
    let Some(open) = &mut runtime.open else { return };
    match models {
        Ok(models) => {
            (open.models, open.models_read) = (models, Asked::Done);
            note_answer(app);
            read_price(app, ctx);
        }
        Err(error) => {
            open.models_read = Asked::Failed;
            note_error(app, ctx, &error);
        }
    }
}

/// Asks what a picture with the chosen settings costs. An earlier price is not good any more.
fn read_price(app: &mut VectorcraftApp, ctx: &Context) {
    let may_ask = may_ask(app);
    let runtime = &mut app.artcraft_generate;
    let Some(open) = &mut runtime.open else { return };
    open.quote = None;
    if !may_ask {
        // The panel asks once it may ([`panel::show`]).
        (open.pricing, open.price) = (None, Price::Checking);
        return;
    }
    convert::complete(&mut runtime.draft, &open.models);
    let Some(settings) = convert::settings(&runtime.draft, &open.models) else {
        (open.pricing, open.price) = (None, Price::None);
        return;
    };
    open.price_asks += 1;
    let asked = open.price_asks;
    (open.pricing, open.price) = (Some(asked), Price::Checking);
    let reads = open.reads.clone();
    start(app, ctx, News::Priced(asked, Box::new(Err(lost()))), move |_, with, _| {
        let quote = with.generator.quote(&settings, &reads);
        News::Priced(asked, Box::new(quote))
    });
}

fn take_price(app: &mut VectorcraftApp, ctx: &Context, asked: u64, quote: Result<Quote, Error>) {
    let Some(open) = &mut app.artcraft_generate.open else { return };
    if open.pricing != Some(asked) {
        return;
    }
    open.pricing = None;
    let was = open.price_was.take();
    match quote {
        Ok(quote) => {
            let now = quote.credits();
            open.price = was.filter(|was| *was != now).map_or(Price::Known(now), |was| Price::changed(was, now));
            open.quote = Some(quote);
            note_answer(app);
        }
        Err(error) => {
            open.price = Price::Unavailable;
            note_error(app, ctx, &error);
        }
    }
}

/// Sends one request for the picture `description` at the price of `quote`, which the person saw. `term` is what the
/// person answered to the question whether it may be sent; without it a saved permission is needed. Nothing is sent
/// while the app is quitting, or when the account that pays is not the one the panel shows.
fn send(app: &mut VectorcraftApp, ctx: &Context, quote: Quote, description: String, term: Option<Term>) {
    if crate::unsaved::quitting(app) {
        app.status(tl!("VectorCraft is quitting, so nothing was sent."));
        return;
    }
    let may_ask = may_ask(app);
    let runtime = &mut app.artcraft_generate;
    let Some(open) = &runtime.open else { return };
    if runtime.front == Front::Sending || runtime.sending > 0 {
        return;
    }
    if !may_ask {
        app.status(tl!("Your ArtCraft account is still being checked, so nothing was sent. Try again in a moment."));
        return;
    }
    let unsent = runtime.unsent.clone();
    let (account, with, records) = (open.account.clone(), open.following.clone(), open.records.clone());
    runtime.front = Front::Sending;
    runtime.sending += 1;
    runtime.used = None;
    runtime.trouble = None;
    let failed = NotSent::Unreachable(lost());
    let failed = News::Sent(Box::new((Err(failed), with.clone())));
    runtime.start(ctx, &account, failed, move |_| {
        let permission = term.map(|term| convert::permission(term, SystemTime::now()));
        let sent = submit(&with.generator, &records, &quote, &description, permission, &unsent);
        News::Sent(Box::new((sent, with)))
    });
}

/// Sends the request, unless `unsent` is cancelled before it goes out. After that only the answer tells whether credits were
/// spent, so nothing stops it.
fn submit(
    generator: &Generator,
    records: &Records,
    quote: &Quote,
    description: &str,
    permission: Option<Permission>,
    unsent: &CancelToken,
) -> Result<Submitted, NotSent> {
    if unsent.is_cancelled() {
        return Err(NotSent::Cancelled);
    }
    let once = match permission {
        Some(Permission::Once) => permission,
        Some(lasting) => {
            allow(records, lasting, unsent)?;
            None
        }
        None => None,
    };
    let approval = quote.approve(description, once, Actor::Person)?;
    generator.submit(approval, unsent)
}

/// Saves the permission `lasting`, and takes it back when `unsent` was cancelled meanwhile: the person can have turned the
/// permission off before it was written.
fn allow(records: &Records, lasting: Permission, unsent: &CancelToken) -> Result<(), NotSent> {
    records.allow(lasting, SystemTime::now(), Actor::Person).map_err(NotSent::Record)?;
    if unsent.is_cancelled() {
        records.forbid().map_err(NotSent::Record)?;
        return Err(NotSent::Cancelled);
    }
    Ok(())
}

fn take_sent(app: &mut VectorcraftApp, ctx: &Context, sent: Result<Submitted, NotSent>) {
    let balance = balance(app);
    let runtime = &mut app.artcraft_generate;
    runtime.front = Front::Form;
    match sent {
        Ok(Submitted::Started(job)) => {
            runtime.front = Front::Job(job.id.clone());
            take_job(app, ctx, job);
            artcraft_account::read_after_charge(app, ctx);
        }
        Ok(Submitted::NotEnoughCredits) => {
            runtime.front = Front::Failed(FailedBecause::NoCredits, None);
            artcraft_account::read_after_charge(app, ctx);
        }
        Ok(Submitted::SignInEnded) => artcraft_account::read_anew(app, ctx),
        Ok(Submitted::Refused(job)) => {
            runtime.front = Front::Job(job.id.clone());
            take_job(app, ctx, job);
            app.artcraft_generate.front = Front::Failed(FailedBecause::Refused, None);
        }
        Ok(Submitted::Unsure(job)) => {
            let id = job.id.clone();
            runtime.front = Front::Job(id.clone());
            if let Some(open) = &mut runtime.open {
                open.question = None;
            }
            look_for(app, ctx, id, balance);
            take_job(app, ctx, job);
        }
        Err(not_sent) => take_not_sent(app, ctx, not_sent),
        // A later version of the account crate can have another answer: the list tells.
        Ok(_) => {}
    }
    // Also after a request that was not sent: a permission can have been saved.
    read_list(app, ctx);
}

/// Reports why the request stopped.
fn take_not_sent(app: &mut VectorcraftApp, ctx: &Context, not_sent: NotSent) {
    match not_sent {
        NotSent::Automation => app.status(tl!("Only the person using the app can spend ArtCraft credits.")),
        NotSent::NoPermission => ask_to_send(app),
        NotSent::BadDescription { .. } => app.status(tl!("The description is empty or too long, so nothing was sent.")),
        NotSent::PriceChanged { was, .. } => {
            if let Some(open) = &mut app.artcraft_generate.open {
                open.price_was = Some(was);
            }
            read_price(app, ctx);
        }
        NotSent::PriceUnknown(error) => {
            if let Some(open) = &mut app.artcraft_generate.open {
                (open.quote, open.price) = (None, Price::Unavailable);
            }
            note_error(app, ctx, &error);
        }
        NotSent::NotEnough { .. } => artcraft_account::read_after_charge(app, ctx),
        NotSent::BalanceUnknown(error) => {
            note_error(app, ctx, &error);
            app.status(tl!("Your balance could not be read, so nothing was sent."));
        }
        NotSent::SignedOut | NotSent::OtherAccount => artcraft_account::read_anew(app, ctx),
        NotSent::ApprovalTooOld => read_price(app, ctx),
        NotSent::Unanswered(id) => app.artcraft_generate.front = Front::Job(id),
        NotSent::Busy => app.status(tl!("One picture is being made. You can start another when it finishes.")),
        NotSent::Record(error) => app.artcraft_generate.trouble = Some(convert::trouble(&error)),
        NotSent::Unreachable(error) => {
            note_error(app, ctx, &error);
            app.status(if error.kind == ErrorKind::Internal {
                tl!("The request stopped, and it is not known whether a picture was started. Look in Recent Pictures.")
            } else {
                tl!("ArtCraft could not be reached, so nothing was sent.")
            });
        }
        _ => {}
    }
}

/// Asks whether the description may be sent, for the price the person pressed.
fn ask_to_send(app: &mut VectorcraftApp) {
    if !may_ask(app) {
        return;
    }
    let runtime = &app.artcraft_generate;
    let Some(quote) = runtime.open.as_ref().and_then(|open| open.quote.clone()) else { return };
    let dialog = SendDialog::new(crate::os_window::name(), quote.credits());
    let question = Question::Send { quote, description: runtime.draft.description.clone() };
    ask(app, dialog, question);
}

/// Opens the dialog of `question`, unless one is open.
fn ask<D: craft::ui::dialog::StackDialog>(app: &mut VectorcraftApp, dialog: D, question: Question) -> bool {
    if app.artcraft_generate.question.is_some() {
        return false;
    }
    let Some(dialogs) = app.dialogs() else { return false };
    let id = dialogs.with(|host| host.open(dialog));
    app.artcraft_generate.question = Some((id, question));
    true
}

/// Closes the open question without an answer. The question of Quit stays.
fn close_question(app: &mut VectorcraftApp, ctx: &Context) {
    let about_the_account = |(_, question): &mut (DialogId, Question)| !matches!(question, Question::Quit(_));
    if let Some((id, _)) = app.artcraft_generate.question.take_if(about_the_account)
        && let Some(dialogs) = app.dialogs()
    {
        dialogs.with(|host| host.cancel_by_id(ctx, id));
    }
}

/// Takes what is new about one picture.
fn take_job(app: &mut VectorcraftApp, ctx: &Context, job: Job) {
    let runtime = &mut app.artcraft_generate;
    let Some(open) = &mut runtime.open else { return };
    open.stale = true;
    let place = open.list.jobs.iter().position(|known| known.id == job.id);
    let before = match place {
        Some(place) => Known::of(&std::mem::replace(&mut open.list.jobs[place], job.clone())),
        // A row the person removed can still have work left, and stays off the list.
        None if runtime.front == Front::Job(job.id.clone()) => {
            open.list.jobs.insert(0, job.clone());
            Known { state: JobState::Sending, private: Privacy::NotYet }
        }
        None => return,
    };
    tell_done(app, ctx, &before, &job);
    settle_front(app, ctx);
}

/// What was known about a picture before its news.
struct Known {
    state: JobState,
    private: Privacy,
}

impl Known {
    fn of(job: &Job) -> Self {
        Self { state: job.state.clone(), private: job.private }
    }
}

/// Tells that the picture `job`, of which `before` was known, is ready, was not made or saved, stays visible to other
/// people, or needs the person's answer.
fn tell_done(app: &mut VectorcraftApp, ctx: &Context, before: &Known, job: &Job) {
    // Without ArtCraft there is no panel to look at.
    let is_on = host(app).is_some();
    let say = move |on: &'static str, off: &'static str| if is_on { on } else { off }.to_owned();
    let runtime = &mut app.artcraft_generate;
    let Some(open) = &mut runtime.open else { return };
    let was_made = |state: &JobState| matches!(state, JobState::Ready { .. } | JobState::FileMissing { .. });
    let not_private = || {
        say(
            tl!("Your picture is ready, but ArtCraft could not make it private. Window > Generate Image tells more."),
            tl!("Your picture is ready, but ArtCraft could not make it private. Turn on ArtCraft in Preferences to try again."),
        )
    };
    match &job.state {
        JobState::Ready { .. } if !was_made(&before.state) => {
            open.previews.remove(&job.id);
            runtime.used = Some((job.price, None));
            let ready = || crate::i18n::tn(job.price, "Your picture is ready. It used {n} credit.", "Your picture is ready. It used {n} credits.");
            tell_when_hidden(app, ctx, if job.private == Privacy::Failed { not_private() } else { ready() });
            artcraft_account::read_after_charge(app, ctx);
        }
        // ArtCraft can ask for a long pause, so the last try can come after the picture was saved.
        state if was_made(state) && job.private == Privacy::Failed && before.private != Privacy::Failed => {
            tell_when_hidden(app, ctx, not_private());
        }
        JobState::Failed(why) if !matches!(before.state, JobState::Failed(_)) => {
            if runtime.front == Front::Job(job.id.clone()) {
                runtime.front = Front::Failed(convert::why_failed(*why), Some(job.price));
            }
            let text = say(
                tl!("ArtCraft did not make the picture. Window > Generate Image tells more."),
                tl!("ArtCraft did not make the picture. Turn on ArtCraft in Preferences to see more."),
            );
            tell_when_hidden(app, ctx, text);
            artcraft_account::read_after_charge(app, ctx);
        }
        JobState::Finished { why: Some(_) } if !matches!(before.state, JobState::Finished { why: Some(_) }) => {
            if tell_not_saved(app, ctx)
                && let Some(worker) = app.artcraft_generate.following.get_mut(&job.id)
            {
                worker.told = true;
            }
        }
        JobState::Unsure if before.state != JobState::Unsure => {
            tell_unsure(app, ctx);
        }
        _ => {}
    }
}

fn tell_not_saved(app: &mut VectorcraftApp, ctx: &Context) -> bool {
    let text = if host(app).is_some() {
        tl!("Your picture is not saved on this computer yet. Window > Generate Image tells more.")
    } else {
        tl!("Your picture is not saved on this computer yet. Turn on ArtCraft in Preferences to try again.")
    };
    tell_when_hidden(app, ctx, text.to_owned())
}

/// Tells of a picture without an answer when the panel is hidden, and whether it did.
fn tell_unsure(app: &mut VectorcraftApp, ctx: &Context) -> bool {
    let text = if host(app).is_some() {
        tl!("ArtCraft did not answer about your picture. Window > Generate Image asks about it.")
    } else {
        tl!("ArtCraft did not answer about your picture. Turn on ArtCraft in Preferences to find it.")
    };
    tell_when_hidden(app, ctx, text.to_owned())
}

fn panel_shown(app: &VectorcraftApp) -> bool {
    host(app).is_some() && crate::panel_docking::panel_body_shown(app, ID) && (app.artcraft_generate.open.is_none() || shown_open(app).is_some())
}

/// Says `text` in the status bar when the panel is hidden.
fn tell_when_hidden(app: &mut VectorcraftApp, ctx: &Context, text: String) -> bool {
    if !panel_shown(app) {
        tell(app, ctx, text);
        return true;
    }
    false
}

/// Says `text` in the status bar and to a screen reader.
fn tell(app: &mut VectorcraftApp, ctx: &Context, text: String) {
    announce(ctx, text.clone(), Politeness::Polite);
    app.status(text);
}

/// Tries again to download the finished picture `id`, into `folder` when the person chose one, or to make it private.
fn try_again(app: &mut VectorcraftApp, ctx: &Context, id: JobId, again: Again, folder: Option<PathBuf>) {
    if !may_ask(app) {
        return;
    }
    let Some(open) = &mut app.artcraft_generate.open else { return };
    if let Some(running) = open.again.get(&id) {
        if *running != again {
            app.status(tl!("The app is still working on this picture. Try again in a moment."));
        }
        return;
    }
    open.again.insert(id.clone(), again);
    open.unknown_address.take_if(|unknown| *unknown == id);
    let failed = News::Retried(id.clone(), again, Box::new(Err(lost())));
    start(app, ctx, failed, move |_, with, _| {
        let result = match again {
            Again::Download => with.generator.download_again(&id, folder.as_deref(), &with.work),
            Again::Private => with.generator.make_private(&id, &with.work),
        };
        News::Retried(id, again, Box::new(result))
    });
}

fn take_retried(app: &mut VectorcraftApp, ctx: &Context, id: &JobId, again: Again, result: Result<Job, Error>) {
    let at_front = app.artcraft_generate.front == Front::Job(id.clone()) && panel_shown(app);
    let Some(open) = &mut app.artcraft_generate.open else { return };
    open.again.remove(id);
    let shows_download_error = at_front && open.job(id).is_some_and(|job| matches!(job.state, JobState::Finished { why: Some(_) }));
    match result {
        Ok(job) => {
            open.previews.remove(id);
            open.large.take_if(|(large, _)| *large == *id);
            note_answer(app);
            take_job(app, ctx, job);
        }
        Err(error) => {
            if error.kind == ErrorKind::UnknownAddress {
                open.unknown_address = Some(id.clone());
            }
            note_error(app, ctx, &error);
            match (again, error.kind) {
                (Again::Private, ErrorKind::RateLimited) => app.status(tl!("ArtCraft is busy. The app tries again to make the picture private.")),
                (Again::Private, _) => app.status(tl!("The picture could not be made private now.")),
                (Again::Download, _) if !shows_download_error => {
                    let text = if host(app).is_some() {
                        tl!("The picture could not be downloaded.")
                    } else {
                        tl!("The picture could not be downloaded. Turn on ArtCraft in Preferences to try again.")
                    };
                    tell(app, ctx, text.to_owned());
                }
                _ => {}
            }
        }
    }
    read_list(app, ctx);
}

/// Notes that the picture `id` to place got to `step`. [`place_when_free`] does the rest.
fn go_on_placing(app: &mut VectorcraftApp, id: &JobId, step: Step) {
    if let Some(placing) = app.artcraft_generate.placing.as_mut().filter(|placing| placing.id == *id) {
        placing.step = step;
    }
}

/// Starts to decode the picture that was read, or places the decoded one, once no script runs, no edit is under way and no
/// dialog is open over the drawing.
fn place_when_free(app: &mut VectorcraftApp, ctx: &Context) {
    if app.session.script_running() || app.asking_dialog_open() || crate::canvas::edit_in_progress(app) {
        return;
    }
    let arrived = |placing: &mut Placing| !matches!(placing.step, Step::Running);
    let Some(Placing { id, trace, drawing, step }) = app.artcraft_generate.placing.take_if(arrived) else { return };
    if shown_open(app).is_none() {
        return;
    }
    match place::go_on(app, step, drawing, trace) {
        Ok(None) => {}
        Ok(Some(decode)) => {
            app.artcraft_generate.placing = Some(Placing { id: id.clone(), trace, drawing, step: Step::Running });
            let failed = News::Decoded(id.clone(), Err(tl!("the file could not be read").to_owned()));
            start(app, ctx, failed, move |_, _, _| News::Decoded(id, decode().map(Box::new).map_err(|error| error.to_string())));
        }
        Err(error) => app.status(error),
    }
}

/// How many pictures are being finished.
pub(crate) fn finishing(app: &VectorcraftApp) -> u64 {
    let runtime = &app.artcraft_generate;
    runtime.following.len() as u64 + u64::from(runtime.sending)
}

/// Whether other people may still see a finished picture of the open account.
pub(crate) fn leaves_visible(app: &VectorcraftApp) -> bool {
    app.artcraft_generate.open.as_ref().is_some_and(|open| open.list.jobs.iter().any(is_visible))
}

/// Whether a picture is being made, and how many finished ones the app has not made private yet. One that it could not make
/// private is not counted: waiting does not change it.
pub(crate) fn unfinished(app: &VectorcraftApp) -> (bool, u32) {
    let runtime = &app.artcraft_generate;
    let Some(open) = &runtime.open else { return (finishing(app) > 0, 0) };
    // A picture whose row the person took off the list is still finished.
    let unlisted = runtime.following.keys().any(|id| open.job(id).is_none());
    let making = unlisted || open.list.jobs.iter().any(|job| matches!(job.state, JobState::Sending | JobState::Making { .. }));
    let not_private = open.list.jobs.iter().filter(|job| is_not_private(job)).count();
    (making || runtime.sending > 0, u32::try_from(not_private).unwrap_or(u32::MAX))
}

/// Drops what went with a graphics context that was replaced: the previews, which the panel reads again, and the open
/// question, whose dialog nobody can answer any more. A Quit it was about is canceled.
pub(crate) fn context_replaced(app: &mut VectorcraftApp) {
    let runtime = &mut app.artcraft_generate;
    runtime.question = None;
    if let Some(open) = &mut runtime.open {
        open.previews.clear();
        open.large = None;
        open.previewing = false;
    }
}

/// Whether the Quit that `by` asks for waits for the person's answer about a picture that is not done. The answer Quit
/// goes on with [`crate::unsaved::quit_with_picture`], and a Quit under way is not asked about again.
pub(crate) fn asks_to_quit(app: &mut VectorcraftApp, by: By) -> bool {
    if crate::unsaved::quitting(app) {
        return false;
    }
    // An open question keeps its answer, also when the picture is done meanwhile.
    if let Some((_, Question::Quit(asked))) = &mut app.artcraft_generate.question {
        // A person's Quit counts, whoever asked first.
        if matches!(by, By::Person(_)) {
            *asked = by;
        }
        return true;
    }
    let (making, not_private) = unfinished(app);
    if !making && not_private == 0 {
        return false;
    }
    if let Some(ctx) = app.ui_ctx.clone() {
        close_question(app, &ctx);
    }
    ask(app, QuitDialog::new(crate::os_window::name(), making, not_private), Question::Quit(by))
}

/// The permission to send descriptions, for the account page. `None` while it is not known.
pub(crate) fn permission(app: &VectorcraftApp) -> Option<PermissionShown> {
    let now = SystemTime::now();
    let open = shown_open(app)?;
    Some(convert::permission_shown(open.list.permission.filter(|permission| !convert::is_over(*permission, now))))
}

/// Reads the list and the permission again for the account page, since another window can have changed them.
pub(crate) fn read_again(app: &mut VectorcraftApp, ctx: &Context) {
    if shown_open(app).is_some() {
        read_rows(app, ctx);
    }
}

/// Takes back the permission to send descriptions and stops any unsent request.
pub(crate) fn forbid(app: &mut VectorcraftApp, ctx: &Context) {
    if shown_open(app).is_none() {
        return;
    }
    app.artcraft_generate.stop_unsent();
    if let Some(open) = &mut app.artcraft_generate.open {
        open.list.permission = None;
    }
    // The records hold it in this process alone then, and the next start reads the permission that is still on the disk.
    let failed = tl_later!(
        "The change could not be saved. This app does not send descriptions until it is closed. Turn the permission off again when it next starts."
    );
    change(app, ctx, failed, Records::forbid);
}

/// Clears the description in the panel, which the next account would see.
pub(crate) fn forget_description(app: &mut VectorcraftApp) {
    app.artcraft_generate.draft.description.clear();
}

/// Removes the descriptions and the picture list of `account` from this computer. The pictures stay, and so do the
/// records of pictures that are not done or that another window works on. Whether nothing is left. Runs on the thread that
/// signed the account out.
pub(crate) fn forget_pictures(folders: &Folders, account: &str) -> bool {
    let Ok(records) = Records::open(folders, &Person::new(account, "")) else { return false };
    let mut kept = BTreeSet::new();
    let erase = |kept: &mut BTreeSet<JobId>| {
        let gone = erase_records(&records, &folders.records, account, kept);
        gone.unwrap_or_else(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    let mut erased = erase(&mut kept);
    let Ok(unfinished) = records.unfinished() else { return false };
    // A record whose file was lost or damaged can still be in memory. Taking its row off the list writes the file, which
    // then goes as well.
    for job in records.jobs().map(|list| list.jobs).unwrap_or_default() {
        let is_done = match job.state {
            JobState::Sending | JobState::Unsure | JobState::Making { .. } | JobState::Finished { .. } => false,
            JobState::Failed(_) => !unfinished.contains(&job.id),
            _ => true,
        };
        if is_done && !kept.contains(&job.id) && records.remove(&job.id).is_ok() {
            // One that could not be written stays in memory, and a later try can still write it.
            let is_written = records.job(&job.id).is_ok_and(|job| job.is_none_or(|job| !job.unsaved));
            erased = erase(&mut kept) && is_written && erased;
        }
    }
    erased && records.jobs().is_ok_and(|list| list.jobs.is_empty() && list.unreadable == 0)
}

/// Takes the rows of `account` that are done off the list and deletes their files, which would keep the descriptions for
/// weeks. The file of a picture that is not saved yet stays, also when the person took its row off the list, and so does
/// that of a picture another window works on; `kept` gets both. Whether none of the account's files is left. Each account
/// has a folder of its own in `folder`.
fn erase_records(records: &Records, folder: &Path, account: &str, kept: &mut BTreeSet<JobId>) -> std::io::Result<bool> {
    let mut gone = true;
    let account_folder: String = Sha256::digest(account.as_bytes()).iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    for folder in std::fs::read_dir(folder)? {
        let folder = folder?.path();
        if !folder.is_dir() {
            continue;
        }
        let own_folder = folder.file_name().and_then(|name| name.to_str()) == Some(account_folder.as_str());
        for file in std::fs::read_dir(&folder)? {
            let file = file?.path();
            if let Some(id) = file.file_name().and_then(|name| name.to_str()).and_then(staged_job) {
                gone &= erase_staging(&file, &folder, account, own_folder, &id);
                continue;
            }
            let is_json = file.extension().is_some_and(|extension| extension == "json");
            let id = file.file_stem().and_then(|name| name.to_str()).and_then(JobId::parse);
            let Some(id) = id.filter(|_| is_json) else { continue };
            match read_record(&file) {
                Ok(record) if record["account"] != account => continue,
                Ok(_) => {}
                // It can be a record of this account.
                Err(error) => {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        kept.insert(id);
                        gone = false;
                    }
                    continue;
                }
            }
            let lock = file.with_extension("lock");
            let Some(_held) = hold(&lock) else {
                kept.insert(id);
                gone = false;
                continue;
            };
            // Another window can have changed or deleted it before the lock was free.
            let record = match read_record(&file) {
                Ok(record) if record["account"] != account => continue,
                Ok(record) => record,
                Err(error) => {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        kept.insert(id);
                        gone = false;
                    }
                    continue;
                }
            };
            // A newer answer in memory can say that a missing picture failed.
            if record_has_work(&record, || records.unfinished().map_or(true, |left| left.contains(&id))) {
                kept.insert(id);
                gone = false;
                continue;
            }
            let is_off = |record: &Value| record["removed"] == true || record["stage"] == "new_try";
            if !is_off(&record) && records.remove(&id).is_err() {
                gone = false;
                continue;
            }
            // The removal can be in memory alone. Lock the folder while checking the file and deleting it.
            let Some(_change) = hold(&folder.join("change.lock")) else {
                kept.insert(id);
                gone = false;
                continue;
            };
            let deleted = match read_record(&file) {
                Ok(record) if record["account"] == account && is_off(&record) && !record_has_work(&record, || true) => std::fs::remove_file(&file),
                Ok(_) => {
                    kept.insert(id);
                    gone = false;
                    continue;
                }
                Err(error) => Err(error),
            };
            match deleted {
                Ok(()) => {
                    // The lock file means nothing without the record.
                    let _ = std::fs::remove_file(&lock);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    kept.insert(id);
                    gone = false;
                }
            }
        }
    }
    Ok(gone)
}

/// Reads a record or staging file within the account library's size limit.
fn read_record(file: &Path) -> std::io::Result<Value> {
    let bytes = craft_image_codecs::read_bounded(std::fs::File::open(file)?, MAX_RECORD)?;
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

/// Whether the file holds a picture that still needs its record.
fn record_has_work(record: &Value, still_missing: impl FnOnce() -> bool) -> bool {
    match record["stage"].as_str() {
        // The person was told of one that could not be made private.
        Some("saved") => record["private"] != "yes" && record["private"] != "failed",
        Some("failed") => record["missing_since"].is_i64() && still_missing(),
        Some("refused" | "new_try") => false,
        _ => true,
    }
}

/// The job named by a staging file from craft_atomic.
fn staged_job(name: &str) -> Option<JobId> {
    let (target, writer) = name.strip_prefix('.')?.strip_suffix(".craft_tmp")?.rsplit_once('.')?;
    let (pid, count) = writer.split_once('-')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (digits(pid) && digits(count)).then_some(())?;
    JobId::parse(target.strip_suffix(".json")?)
}

/// Whether the staging file is gone or belongs to another account.
fn erase_staging(file: &Path, folder: &Path, account: &str, own_folder: bool, id: &JobId) -> bool {
    use std::io::ErrorKind::NotFound;

    // Updates hold the change lock. The first write can hold only the job lock.
    let locks = hold(&folder.join("change.lock")).and_then(|change| hold(&folder.join(format!("{}.lock", id.as_str()))).map(|job| (change, job)));
    let ours = match read_record(file) {
        Ok(record) => record["account"].as_str().map(|owner| owner == account),
        Err(error) if error.kind() == NotFound => return true,
        Err(_) => return false,
    };
    if !ours.unwrap_or(own_folder) {
        return true;
    }
    let Some(_locks) = locks else { return false };
    match std::fs::remove_file(file) {
        Ok(()) => true,
        Err(error) => error.kind() == NotFound,
    }
}

/// Tries to take a file lock. `None` if the lock is busy or cannot be opened.
fn hold(lock: &Path) -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock).ok()?;
    file.try_lock().is_ok().then_some(file)
}

/// Closes the panel, which goes with the setting.
fn close_panel(app: &mut VectorcraftApp) {
    if crate::panel_docking::open(&app.ui, ID)
        && let Err(error) = app.run("window.panel.close", json!({"panel": ID}))
    {
        app.status(error);
    }
}

/// Whether the control that `ui.find` found for `params` and describes as `found` belongs to the panel, whose controls hold
/// descriptions, or to a menu one of them opened, or is a tooltip over the panel or with a description in it. A dialog or
/// another panel that lies over the panel is found.
pub(crate) fn hides(app: &VectorcraftApp, ctx: &Context, params: &Value, found: &Value) -> bool {
    let Some(drawn) = &app.artcraft_generate.drawn else { return false };
    let Some(tree) = WindowHost::of(ctx).access_tree(egui::ViewportId::ROOT) else { return false };
    let (nodes, body) = (&tree.update().nodes, drawn.body.accesskit_id());
    // The tree is of the last pass, so it still has a panel that was closed since.
    if !nodes.iter().any(|(id, _)| *id == body) {
        return false;
    }
    let Ok(control) = Target::from_params(params).and_then(|target| target.find(&tree)) else { return false };
    // An open menu stands beside the panel in the tree. A combo box names its list, and the menu of a button has its name.
    let above = |id: NodeId| {
        let opens = |node: &Node| node.is_expanded() == Some(true) && node.controls().contains(&id);
        nodes.iter().find(|(_, node)| opens(node)).map(|(opener, _)| *opener).or_else(|| access_parent(nodes, id))
    };
    let mut in_tooltip = false;
    for id in std::iter::successors(Some(NodeId(control.raw())), |id| above(*id)).take(DEEPEST) {
        if id == body {
            return true;
        }
        if let Some((_, node)) = nodes.iter().find(|(node_id, _)| *node_id == id) {
            if node.role() == Role::Menu && node.label().is_some_and(|label| panel_has_button(nodes, body, label)) {
                return true;
            }
            in_tooltip |= node.role() == Role::Tooltip;
        }
    }
    let side = |at: usize| found["rect"][at].as_f64().map(|side| side as f32);
    let center = || Some(egui::pos2(side(0)? + side(2)? * 0.5, side(1)? + side(3)? * 0.5));
    let lies_over = || center().is_some_and(|center| drawn.place.contains(center));
    let mut jobs = app.artcraft_generate.open.iter().flat_map(|open| &open.list.jobs);
    in_tooltip && (lies_over() || jobs.any(|job| found["name"] == job.description.as_str()))
}

/// The node that holds `id` in an access tree of `nodes`.
fn access_parent(nodes: &[(NodeId, Node)], id: NodeId) -> Option<NodeId> {
    nodes.iter().find(|(_, node)| node.children().contains(&id)).map(|(parent, _)| *parent)
}

/// Whether a button named `label` stands in `body`.
fn panel_has_button(nodes: &[(NodeId, Node)], body: NodeId, label: &str) -> bool {
    nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        .any(|(id, _)| std::iter::successors(access_parent(nodes, *id), |id| access_parent(nodes, *id)).take(DEEPEST).any(|id| id == body))
}

/// The credits of the signed-in account, as they were last read.
fn balance(app: &VectorcraftApp) -> Option<u64> {
    match &app.artcraft_account.account {
        Some(Account::SignedIn(SignedIn { balance: Balance::Known(credits), .. })) => Some(*credits),
        _ => None,
    }
}

/// Whether the person is acting on a panel that belongs to an open account, with ArtCraft on.
fn person_may(app: &VectorcraftApp) -> bool {
    by_person(app) && shown_open(app).is_some()
}

#[cfg(test)]
pub(super) mod tests;
