//! Draws the Generate Image panel ([`craft::artcraft_ui::GeneratePanel`]) and does what the person asks for in it.

use std::path::PathBuf;
use std::time::SystemTime;

use craft::artcraft_account::generate::{Actor, Job, JobId, JobState};
use craft::artcraft_account::{CreditNotice, WebPage, credit_notice};
use craft::artcraft_ui::{
    CreditNews, CreditNewsKind, GenerateAction, GeneratePanel, GenerateView, Models, NewTryDialog, NewTryRequest, NotSaved, PictureId, Price,
    Question as PanelQuestion, QuitDialog, QuitRequest, Reach, SendDialog, SendRequest, StopWaitingDialog, StopWaitingRequest, Work,
};
use craft::host::{PickKind, PickRequest};
use craft::i18n::{CalendarDate, DateTime, TimeZone};
use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::{DialogId, StackDialog};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Stack;
use craft::ui::sections::Panel;
use egui::{Context, Ui};
use serde_json::Value;

use super::{
    Again, Asked, Drawn, Front, LARGE, News, Open, PREVIEWS, Placing, Question, SMALL, Step, ask, balance, change, close_question, is_unsure,
    look_for, may_ask, person_may, read_list, read_models, read_price, send, settle_front, shown_open, start, try_again,
};
use crate::VectorcraftApp;
use crate::artcraft_account::{self, Place, by_person, host};
use crate::artcraft_generate::{convert, place};
use crate::file_asks::{self, Owner};

/// Draws the panel and does what the person asked for in it.
pub(in crate::artcraft_generate) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if host(app).is_none() {
        return off(app, ui);
    }
    // In the accessibility tree the dock leaves out the `Ui` it gives, so the panel's controls stand in one of their own
    // ([`super::hidden_in`]).
    ui.scope(|ui| show_account(app, ui));
}

fn show_account(app: &mut VectorcraftApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    artcraft_account::read_when_due(app, &ctx, Place::Panel);
    let came_back = note_drawn(app, ui);
    if by_person(app) {
        if came_back && shown_open(app).is_some() {
            read_list(app, &ctx);
        }
        read_due(app, &ctx);
    }
    if shown_open(app).is_some() {
        read_previews(app, &ctx);
        keep_what_is_left(app);
    }
    let Some(account) = app.artcraft_account.account.clone() else {
        plain(ui, |ui| artcraft_account::not_read(app, ui));
        return;
    };
    let view = view(app);
    let (draft, notices) = (&mut app.artcraft_generate.draft, &mut app.artcraft_account.notices);
    if let Some(action) = GeneratePanel::new(crate::os_window::name(), &account, &view, draft, notices).show(ui) {
        act(app, &ctx, action);
    }
}

/// The panel with only text and buttons in it.
fn plain(ui: &mut Ui, mut contents: impl FnMut(&mut Ui)) {
    Panel::new(tl!("Generate Image")).id_salt("generate image").show(ui, |ui, _| {
        Stack::new().show(ui, |ui, _| contents(ui));
    });
}

/// What a workspace that kept the panel shows while the app does not use ArtCraft.
fn off(app: &mut VectorcraftApp, ui: &mut Ui) {
    plain(ui, |ui| {
        if app.services.artcraft.is_none() {
            Text::new(tl!("This version of the app does not use ArtCraft.")).shade(Shade::Muted).show(ui);
            return;
        }
        Text::new(tl!("This app does not use ArtCraft now. Turn it on in Preferences to make pictures.")).shade(Shade::Muted).show(ui);
        if Button::new(tl!("Open Preferences")).show(ui).clicked() && by_person(app) {
            crate::prefs_dialog::go_to(app, artcraft_account::PAGE);
        }
    });
}

/// Notes how the panel is drawn. Whether it was just opened or its window has the focus again.
fn note_drawn(app: &mut VectorcraftApp, ui: &Ui) -> bool {
    let (pass, focused) = (ui.ctx().cumulative_pass_nr(), ui.input(|input| input.focused));
    let place = if ui.ctx().viewport_id() == egui::ViewportId::ROOT { ui.max_rect() } else { egui::Rect::NOTHING };
    let last = app.artcraft_generate.drawn.replace(Drawn { pass, place, body: ui.unique_id(), focused });
    last.is_none_or(|last| pass > last.pass + 1 || (focused && !last.focused))
}

/// Asks for the models, for the price and about a picture without an answer when the panel does not have that.
fn read_due(app: &mut VectorcraftApp, ctx: &Context) {
    if !may_ask(app) {
        return;
    }
    if app.artcraft_generate.open.as_ref().is_some_and(|open| open.question.is_none()) {
        settle_front(app, ctx);
    }
    let Some(open) = &app.artcraft_generate.open else { return };
    let priced = open.quote.is_some() || open.pricing.is_some() || matches!(open.price, Price::Unavailable);
    match open.models_read {
        Asked::No => read_models(app, ctx),
        Asked::Done if !priced => read_price(app, ctx),
        _ => {}
    }
}

/// Decodes the next picture the panel shows, one at a time.
fn read_previews(app: &mut VectorcraftApp, ctx: &Context) {
    let runtime = &mut app.artcraft_generate;
    let front = if let Front::Job(id) = &runtime.front { Some(id) } else { None };
    let Some(open) = &mut runtime.open else { return };
    if open.previewing {
        return;
    }
    let file = |job: &Job| if let JobState::Ready { file } = &job.state { Some((job.id.clone(), file.clone())) } else { None };
    let large = front.filter(|id| open.large.as_ref().is_none_or(|(large, _)| large != *id)).and_then(|id| open.job(id)).and_then(file);
    let small = || open.list.jobs.iter().take(PREVIEWS).filter(|job| !open.previews.contains_key(&job.id)).find_map(file);
    let next = large.map(|(id, file)| (id, file, LARGE)).or_else(|| small().map(|(id, file)| (id, file, SMALL)));
    let Some((id, file, side)) = next else { return };
    open.previewing = true;
    if side == LARGE {
        open.large = Some((id.clone(), None));
    }
    start(app, ctx, News::Preview(id.clone(), side, None), move |_, _, _| News::Preview(id, side, place::preview(&file, side)));
}

fn today() -> CalendarDate {
    DateTime::from_system(SystemTime::now(), TimeZone::Local).date
}

/// The day as the records keep it.
fn day(date: CalendarDate) -> String {
    format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)
}

/// Keeps the balance after the picture that finished last, once it was read. A later balance is about something else.
fn keep_what_is_left(app: &mut VectorcraftApp) {
    let now = balance(app).filter(|_| app.artcraft_account.balance_is_current());
    if let Some((_, left)) = &mut app.artcraft_generate.used
        && left.is_none()
    {
        *left = now;
    }
}

/// What the panel shows beside the account and the draft.
pub(super) fn view(app: &VectorcraftApp) -> GenerateView {
    let runtime = &app.artcraft_generate;
    let mut view = GenerateView::new(today());
    view.document_open = place::active_drawing(app).is_some();
    let open = shown_open(app);
    if (runtime.open.is_some() && open.is_none()) || runtime.key.as_ref().is_some_and(|(id, _)| !app.artcraft_account.shows(id)) {
        return view;
    }
    view.reach = runtime.reach;
    view.trouble = runtime.trouble;
    view.left_visible = runtime.left_visible;
    let Some(open) = open else {
        if runtime.trouble.is_some() {
            view.models = Models::Failed;
        }
        return view;
    };
    view.models = match open.models_read {
        Asked::Done => Models::Ready(open.models.iter().map(convert::choice).collect()),
        Asked::Failed => Models::Failed,
        _ => Models::Loading,
    };
    view.price = open.price;
    view.work = work(&runtime.front, open);
    let waits = |id: &JobId| runtime.front == Front::Job(id.clone()) && open.job(id).is_some_and(is_unsure);
    if open.question.as_ref().is_some_and(|asking| asking.service_failed && asking.is_lost() && waits(&asking.id)) {
        // Try Again in the notice starts another search.
        view.reach = Reach::NotResponding;
    }
    let recent = |job: &Job| {
        let mut row = job.clone();
        if open.again.get(&job.id) == Some(&Again::Download) {
            row.state = JobState::Finished { why: None };
        }
        convert::recent(&row, open.previews.get(&job.id).cloned().flatten())
    };
    view.recent = open.list.jobs.iter().map(recent).collect();
    view.unreadable = open.list.unreadable;
    view.first_time = !may_send(open);
    view.credit = credit(app, open, &view.work);
    view
}

/// Whether a saved permission to send descriptions is in force.
fn may_send(open: &Open) -> bool {
    open.list.permission.is_some_and(|permission| !convert::is_over(permission, SystemTime::now()))
}

/// The picture at the top of the panel.
fn work(front: &Front, open: &Open) -> Work {
    let id = match front {
        Front::Form => return Work::Idle,
        Front::Sending => return Work::Sending,
        Front::Failed(why, price) => return Work::failed(*why, *price),
        Front::Job(id) => id,
    };
    let Some(job) = open.job(id) else { return Work::Idle };
    let making = |percent| if job.waiting { Work::making(convert::picture_id(id), percent, job.price) } else { Work::Idle };
    match &job.state {
        JobState::Sending => Work::Sending,
        JobState::Making { percent } => making(*percent),
        JobState::Finished { why: None } => making(None),
        JobState::Finished { .. } if open.again.contains_key(id) => Work::making(convert::picture_id(id), None, job.price),
        JobState::Finished { why: Some(why) } => {
            let why = if open.unknown_address.as_ref() == Some(id) { NotSaved::Address } else { convert::why_not_saved(*why) };
            Work::not_saved(convert::picture_id(id), why)
        }
        JobState::Ready { .. } => {
            let picture = open.large.as_ref().filter(|(large, _)| large == id).and_then(|(_, picture)| picture.clone());
            Work::finished(convert::picture_id(id), picture, convert::private_state(job.private), true)
        }
        JobState::Failed(why) => Work::failed(convert::why_failed(*why), Some(job.price)),
        JobState::Unsure => question(id, open),
        _ => Work::Idle,
    }
}

/// The question about the picture `id`. It shows once the credits before the request are known.
fn question(id: &JobId, open: &Open) -> Work {
    let Some(asking) = open.question.as_ref().filter(|asking| asking.id == *id) else { return Work::Idle };
    let Some(was) = asking.was else { return Work::Idle };
    let mut question = PanelQuestion::new(convert::picture_id(id), was);
    question.looking = asking.looking;
    question.searched = asking.searched;
    question.balance_now = asking.now;
    question.candidates = convert::question_rows(&asking.found, tl!("Unknown model"));
    Work::Unsure(question)
}

/// What there is to say about the credits: what the picture that finished last used, then that the balance is too low
/// for the chosen settings, then, once a day, that it is enough for a few pictures only.
fn credit(app: &VectorcraftApp, open: &Open, work: &Work) -> Option<CreditNews> {
    let runtime = &app.artcraft_generate;
    let price = open.quote.as_ref().map(craft::artcraft_account::generate::Quote::credits);
    if let Some((used, left)) = runtime.used {
        let low = match credit_notice(left, price.or(Some(used))) {
            CreditNotice::Low { pictures } => Some(pictures),
            _ => None,
        };
        return Some(CreditNews::used(1, used, left, low));
    }
    if matches!(work, Work::Sending | Work::Making { .. }) {
        return None;
    }
    let balance = balance(app)?;
    match credit_notice(Some(balance), price) {
        CreditNotice::NotEnough { .. } => {
            let model = convert::model_of(&runtime.draft, &open.models);
            let size = open.quote.as_ref().map(|quote| quote.settings().size);
            let smaller = model.zip(size).is_some_and(|(model, size)| convert::has_smaller(model, size));
            Some(CreditNews::not_enough(price?, balance, smaller))
        }
        CreditNotice::Low { pictures } if runtime.low_shown || open.list.low_told.as_deref() != Some(&*day(today())) => {
            Some(CreditNews::low(balance, pictures))
        }
        _ => None,
    }
}

/// The picture of the list that `id` names.
fn picked(app: &VectorcraftApp, id: &PictureId) -> Option<Job> {
    app.artcraft_generate.open.as_ref()?.job(&convert::job_id(id)?).cloned()
}

/// Where the file of the picture `id` is.
fn file_of(app: &VectorcraftApp, id: &PictureId) -> Option<PathBuf> {
    match picked(app, id)?.state {
        JobState::Ready { file } => Some(file),
        _ => None,
    }
}

/// Does what was asked for in the panel. What costs, sends, answers or gives up something is for the person alone.
pub(super) fn act(app: &mut VectorcraftApp, ctx: &Context, action: GenerateAction) {
    if app.artcraft_generate.open.is_some() && shown_open(app).is_none() && !matches!(action, GenerateAction::Account(_)) {
        return;
    }
    match action {
        GenerateAction::Changed => {
            if let Some(open) = &mut app.artcraft_generate.open {
                // The next pass of the person asks for the price ([`read_due`]).
                (open.quote, open.pricing, open.price) = (None, None, Price::Checking);
            }
            ctx.request_repaint();
        }
        GenerateAction::Dismissed(CreditNewsKind::Used) => app.artcraft_generate.used = None,
        GenerateAction::Dismissed(CreditNewsKind::Low) => {
            app.artcraft_generate.low_shown = false;
            keep_low_told(app, ctx);
        }
        GenerateAction::LowShown => {
            app.artcraft_generate.low_shown = true;
            keep_low_told(app, ctx);
        }
        action if by_person(app) => act_for_person(app, ctx, action),
        _ => {}
    }
}

/// Keeps that the person was told today that the credits are low.
fn keep_low_told(app: &mut VectorcraftApp, ctx: &Context) {
    let day = day(today());
    let Some(open) = &mut app.artcraft_generate.open else { return };
    if open.list.low_told.as_ref() != Some(&day) {
        open.list.low_told = Some(day.clone());
        open.stale = true;
        // Without a record the notice shows once more after a restart.
        start(app, ctx, News::Quiet, move |_, _, records| {
            let _ = records.set_low_told(&day);
            News::Quiet
        });
    }
}

fn act_for_person(app: &mut VectorcraftApp, ctx: &Context, action: GenerateAction) {
    if matches!(action, GenerateAction::RetryModels | GenerateAction::RetryConnection) && app.artcraft_generate.open.is_none() {
        // The records could not be opened. Without the key, the next frame opens them again.
        app.artcraft_generate.key = None;
        ctx.request_repaint();
    }
    match action {
        GenerateAction::Account(action) => artcraft_account::act_from_panel(app, ctx, action),
        GenerateAction::Generate { credits, .. } => generate(app, ctx, credits),
        GenerateAction::RetryModels => read_models(app, ctx),
        GenerateAction::RetryPrice => read_price(app, ctx),
        GenerateAction::RetryConnection => {
            app.artcraft_generate.reconnecting = true;
            artcraft_account::start_reading(app, ctx, true);
            // The models are asked for even when a price cannot be, and the price follows them.
            read_models(app, ctx);
            read_list(app, ctx);
        }
        GenerateAction::StopWaiting => {
            if let Front::Job(id) = app.artcraft_generate.front.clone() {
                ask(app, StopWaitingDialog::new(), Question::StopWaiting(id));
            }
        }
        GenerateAction::BackToForm => {
            app.artcraft_generate.front = Front::Form;
            settle_front(app, ctx);
        }
        GenerateAction::TryAgain(id) => {
            let Some(job) = picked(app, &id) else { return };
            app.artcraft_generate.draft = convert::draft_of(&job);
            app.artcraft_generate.front = Front::Form;
            read_price(app, ctx);
            settle_front(app, ctx);
        }
        GenerateAction::Place(id) => start_placing(app, ctx, &id, false),
        GenerateAction::PlaceAndTrace(id) => start_placing(app, ctx, &id, true),
        GenerateAction::ShowInFolder(id) => {
            let Some(file) = file_of(app, &id) else { return };
            let shown = crate::io::reveal_path(app, "Show in Folder", &file.to_string_lossy());
            say_error(app, shown);
        }
        GenerateAction::OpenFolder => open_folder(app),
        GenerateAction::DownloadAgain(id) => {
            if let Some(job) = picked(app, &id) {
                try_again(app, ctx, job.id, Again::Download, None);
            }
        }
        GenerateAction::MakePrivate(id) => {
            if let Some(job) = picked(app, &id) {
                try_again(app, ctx, job.id, Again::Private, None);
            }
        }
        GenerateAction::ChooseFolder(id) => choose_folder(app, ctx, &id),
        GenerateAction::OpenOnWebsite(id) => open_on_website(app, ctx, &id),
        GenerateAction::Remove(id) => {
            if let Some(job) = picked(app, &id) {
                let failed = tl_later!("The picture could not be taken off the list.");
                change(app, ctx, failed, move |records| records.remove(&job.id));
            }
        }
        GenerateAction::OpenLibrary => app.open_url(WebPage::Library.address()),
        GenerateAction::GetHelp => app.open_url(WebPage::Help.address()),
        GenerateAction::CheckAgain(id) => {
            if let Some(job) = picked(app, &id) {
                look_for(app, ctx, job.id, None);
            }
        }
        GenerateAction::AnswerQuestion(id) => {
            if let Some(job) = picked(app, &id) {
                app.artcraft_generate.front = Front::Job(job.id);
                settle_front(app, ctx);
            }
        }
        GenerateAction::ThisIsMine { picture, candidate, .. } => adopt(app, ctx, &picture, &candidate),
        GenerateAction::NoneOfThese(id) => {
            if let Some(job) = picked(app, &id) {
                ask(app, NewTryDialog::new(), Question::NewTry(job.id));
            }
        }
        _ => {}
    }
}

/// The person pressed Generate at the price of `credits`.
fn generate(app: &mut VectorcraftApp, ctx: &Context, credits: u64) {
    let runtime = &app.artcraft_generate;
    let Some(open) = &runtime.open else { return };
    let settings = convert::settings(&runtime.draft, &open.models);
    let same = |quote: &&craft::artcraft_account::generate::Quote| quote.credits() == credits && Some(quote.settings()) == settings.as_ref();
    let Some(quote) = open.quote.as_ref().filter(same).cloned() else { return read_price(app, ctx) };
    if may_send(open) {
        let description = runtime.draft.description.clone();
        send(app, ctx, quote, description, None);
    } else {
        super::ask_to_send(app);
    }
}

fn say_error(app: &mut VectorcraftApp, result: Result<(), String>) {
    if let Err(error) = result {
        app.status(crate::i18n::msg(&error));
    }
}

/// Reads the picture file and remembers the active drawing and its revert count.
fn start_placing(app: &mut VectorcraftApp, ctx: &Context, id: &PictureId, trace: bool) {
    let (Some(file), Some(id), Some(drawing)) = (file_of(app, id), convert::job_id(id), place::active_drawing(app)) else { return };
    if app.artcraft_generate.placing.is_some() {
        return;
    }
    app.artcraft_generate.placing = Some(Placing { id: id.clone(), trace, drawing, step: Step::Running });
    let failed = News::Read(id.clone(), Err(tl!("the file could not be read").to_owned()));
    start(app, ctx, failed, move |_, _, _| News::Read(id, place::params(&file)));
}

/// Shows the folder of the pictures in the file manager.
fn open_folder(app: &mut VectorcraftApp) {
    let Some(folders) = host(app).and_then(|host| host.folders) else { return };
    let ready = |job: &Job| if let JobState::Ready { file } = &job.state { Some(file.clone()) } else { None };
    let newest = app.artcraft_generate.open.as_ref().and_then(|open| open.list.jobs.iter().find_map(ready));
    match place::folder(newest.as_deref(), &folders.pictures) {
        Some(folder) => {
            let opened = crate::io::open_in_app(app, "Open Folder", &folder.to_string_lossy());
            say_error(app, opened);
        }
        None => app.status(tl!("There is no folder of pictures yet. It is made with the first picture.")),
    }
}

/// Asks for a folder for the finished picture `id` and downloads it there. The folder is for this picture alone.
fn choose_folder(app: &mut VectorcraftApp, ctx: &Context, id: &PictureId) {
    let Some(job) = picked(app, id) else { return };
    if !file_asks::can(app, PickKind::Folder) {
        app.status(tl!("A folder cannot be chosen in this window."));
        return;
    }
    let Some(account) = app.artcraft_generate.open.as_ref().map(|open| open.account.clone()) else { return };
    let current = move |app: &VectorcraftApp| shown_open(app).is_some_and(|open| open.account == account);
    let ctx = ctx.clone();
    file_asks::ask_while(app, PickRequest::folder("generated pictures"), Owner::Free, current, move |app, picked| {
        if let Some(folder) = picked.first_path().filter(|_| person_may(app) && !app.automation_asked()) {
            let folder = folder.to_owned();
            try_again(app, &ctx, job.id, Again::Download, Some(folder));
        }
        Ok(Value::Null)
    });
}

/// Opens the picture `id` in the browser. Its address is private, so neither the status bar nor the log names it.
fn open_on_website(app: &mut VectorcraftApp, ctx: &Context, id: &PictureId) {
    let (Some(host), Some(job)) = (host(app), picked(app, id)) else { return };
    let Some(address) = job.web_address() else {
        app.open_url(WebPage::Library.address());
        return;
    };
    start(app, ctx, News::Browser(false), move |_, _, _| News::Browser((host.open_page)(address.expose())));
}

/// The picture `candidate` of the account is the one the question about `id` looks for.
fn adopt(app: &mut VectorcraftApp, ctx: &Context, id: &PictureId, candidate: &str) {
    if !may_ask(app) {
        return;
    }
    let Some(open) = &app.artcraft_generate.open else { return };
    let Some(asking) = open.question.as_ref().filter(|asking| convert::picture_id(&asking.id) == *id && !asking.looking) else { return };
    let Some(candidate) = candidate.parse::<usize>().ok().and_then(|at| asking.found.get(at)).cloned() else { return };
    let id = asking.id.clone();
    let failed = News::Adopted(id.clone(), Box::new(Err(super::lost())));
    start(app, ctx, failed, move |_, with, _| {
        let adopted = with.generator.adopt(&id, &candidate, Actor::Person);
        News::Adopted(id, Box::new(adopted))
    });
}

/// The answer of the open dialog `id`. `Some(None)` when it is gone without one.
fn answer<D: StackDialog>(app: &VectorcraftApp, id: DialogId) -> Option<Option<D::Result>> {
    let dialogs = app.dialogs()?;
    dialogs.with(|host| match host.take_by_id::<D>(id) {
        Some(result) => Some(result.ok()),
        None => (!host.stack().contains(id)).then_some(None),
    })
}

/// Takes the answer to the open question.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &Context) {
    if shown_open(app).is_none() {
        close_question(app, ctx);
    }
    let Some((id, question)) = app.artcraft_generate.question.take() else { return };
    let person = person_may(app);
    match &question {
        Question::Send { quote, description } => match answer::<SendDialog>(app, id) {
            None => {
                app.artcraft_generate.question = Some((id, question));
                // Another price or other settings: the answer would be about something the person no longer sees.
                if !is_offered(app) {
                    close_question(app, ctx);
                }
            }
            Some(Some(SendRequest::Send { term, .. })) if person => send(app, ctx, quote.clone(), description.clone(), Some(term)),
            Some(_) => {}
        },
        Question::StopWaiting(job) => match answer::<StopWaitingDialog>(app, id) {
            None => app.artcraft_generate.question = Some((id, question)),
            Some(Some(StopWaitingRequest::Stop)) if person => {
                let job = job.clone();
                app.artcraft_generate.front = Front::Form;
                if let Some(known) = app.artcraft_generate.open.as_mut().and_then(|open| open.list.jobs.iter_mut().find(|known| known.id == job)) {
                    known.waiting = false;
                }
                change(app, ctx, tl_later!("The change could not be saved."), move |records| records.stop_waiting(&job));
            }
            Some(_) => {}
        },
        Question::NewTry(job) => match answer::<NewTryDialog>(app, id) {
            None => {
                let help = app.dialogs().and_then(|dialogs| dialogs.with(|host| host.get_mut_by_id::<NewTryDialog>(id)?.take_request()));
                app.artcraft_generate.question = Some((id, question));
                if help == Some(NewTryRequest::Help) && person {
                    app.open_url(WebPage::Help.address());
                }
            }
            Some(Some(NewTryRequest::Allow)) if person => {
                let job = job.clone();
                let failed = tl_later!("The change could not be saved, so the question stays.");
                change(app, ctx, failed, move |records| records.allow_new_try(&job, Actor::Person));
            }
            Some(_) => {}
        },
        Question::Quit(by) => match answer::<QuitDialog>(app, id) {
            None => app.artcraft_generate.question = Some((id, question)),
            Some(Some(QuitRequest::Quit)) => {
                if let Err(error) = crate::unsaved::quit_with_picture(app, by.clone()) {
                    app.status(error);
                }
            }
            Some(_) => {}
        },
    }
}

/// Whether the panel still offers what the question about sending is about.
fn is_offered(app: &VectorcraftApp) -> bool {
    let Some((_, Question::Send { quote, .. })) = &app.artcraft_generate.question else { return true };
    let offered = app.artcraft_generate.open.as_ref().and_then(|open| open.quote.as_ref());
    offered.is_some_and(|offered| offered.credits() == quote.credits() && offered.settings() == quote.settings())
}
