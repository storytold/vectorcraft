//! What the account crate says about models, prices and pictures, in the words of the panel, and back.

use std::time::{Duration, SystemTime};

use craft::artcraft_account::generate::{
    Candidate, Failure, Job, JobId, JobState, MAX_DESCRIPTION, Model, ModelId, Permission, Privacy, SaveProblem, Settings, Shape, Size,
};
use craft::artcraft_account::{Error, ErrorKind};
use craft::artcraft_ui::{
    Draft, FailedBecause, ModelChoice, ModelKey, NotSaved, PermissionShown, PictureId, PrivateState, QuestionRow, RecentPicture, RecentState,
    RecordTrouble, ShapeKey, SizeKey, Term, Thumbnail,
};
use craft::i18n::{DateTime, TimeZone};

const HOUR: Duration = Duration::from_secs(60 * 60);

/// The shapes the panel can name, each with its key there.
const SHAPES: [(Shape, &str); 11] = [
    (Shape::Square, "square"),
    (Shape::ThreeByTwo, "3:2"),
    (Shape::TwoByThree, "2:3"),
    (Shape::FourByThree, "4:3"),
    (Shape::ThreeByFour, "3:4"),
    (Shape::FiveByFour, "5:4"),
    (Shape::FourByFive, "4:5"),
    (Shape::SixteenByNine, "16:9"),
    (Shape::NineBySixteen, "9:16"),
    (Shape::TwentyOneByNine, "21:9"),
    (Shape::NineByTwentyOne, "9:21"),
];

/// The sizes, the smallest first, each with its key in the panel.
const SIZES: [(Size, &str); 3] = [(Size::OneK, "1K"), (Size::TwoK, "2K"), (Size::FourK, "4K")];

fn shape_key(shape: Shape) -> Option<ShapeKey> {
    SHAPES.iter().find(|(known, _)| *known == shape).map(|(_, key)| ShapeKey::new(*key))
}

fn shape_of(key: &ShapeKey) -> Option<Shape> {
    SHAPES.iter().find(|(_, known)| *known == key.as_str()).map(|(shape, _)| *shape)
}

fn size_key(size: Size) -> Option<SizeKey> {
    SIZES.iter().find(|(known, _)| *known == size).map(|(_, key)| SizeKey::new(*key))
}

fn size_of(key: &SizeKey) -> Option<Size> {
    SIZES.iter().find(|(_, known)| *known == key.as_str()).map(|(size, _)| *size)
}

/// The model as the panel offers it.
pub(super) fn choice(model: &Model) -> ModelChoice {
    let shapes = model.shapes.iter().copied().filter_map(shape_key).collect();
    let sizes = model.sizes.iter().copied().filter_map(size_key).collect();
    let limit = model.description_limit.unwrap_or(MAX_DESCRIPTION);
    ModelChoice::new(ModelKey::new(model.id.as_str()), model.name.clone(), shapes, sizes, limit)
}

/// The model the draft names.
pub(super) fn model_of<'m>(draft: &Draft, models: &'m [Model]) -> Option<&'m Model> {
    let key = draft.model.as_ref()?;
    models.iter().find(|model| model.id.as_str() == key.as_str())
}

/// Gives the draft a model where it has none, and a shape and a size where it has none that the model offers. A model
/// that is not offered any more stays, and the panel asks for another one.
pub(super) fn complete(draft: &mut Draft, models: &[Model]) {
    let model = if draft.model.is_some() { model_of(draft, models) } else { models.first() };
    let Some(model) = model else { return };
    draft.model = Some(ModelKey::new(model.id.as_str()));
    if draft.shape.as_ref().and_then(shape_of).is_none_or(|shape| !model.shapes.contains(&shape)) {
        draft.shape = shape_key(model.default_shape);
    }
    if draft.size.as_ref().and_then(size_of).is_none_or(|size| !model.sizes.contains(&size)) {
        draft.size = size_key(model.default_size);
    }
}

/// What the draft asks for, once `models` offer all of it.
pub(super) fn settings(draft: &Draft, models: &[Model]) -> Option<Settings> {
    let model = model_of(draft, models)?;
    let shape = draft.shape.as_ref().and_then(shape_of).filter(|shape| model.shapes.contains(shape))?;
    let size = draft.size.as_ref().and_then(size_of).filter(|size| model.sizes.contains(size))?;
    Some(Settings { model: model.id.clone(), shape, size })
}

/// Whether `model` has a size below `size`.
pub(super) fn has_smaller(model: &Model, size: Size) -> bool {
    let rank = |size: Size| SIZES.iter().position(|(known, _)| *known == size);
    model.sizes.iter().any(|&other| rank(other) < rank(size))
}

/// The description and the settings of `job`, for another try.
pub(super) fn draft_of(job: &Job) -> Draft {
    let mut draft = Draft::default();
    draft.description = job.description.clone();
    draft.model = Some(ModelKey::new(ModelId::as_str(&job.settings.model)));
    draft.shape = shape_key(job.settings.shape);
    draft.size = size_key(job.settings.size);
    draft
}

pub(super) fn picture_id(id: &JobId) -> PictureId {
    PictureId::new(id.as_str())
}

pub(super) fn job_id(id: &PictureId) -> Option<JobId> {
    JobId::parse(id.as_str())
}

pub(super) const fn private_state(private: Privacy) -> PrivateState {
    match private {
        Privacy::Private => PrivateState::Private,
        Privacy::NotYet => PrivateState::Working,
        _ => PrivateState::Failed,
    }
}

pub(super) const fn why_failed(failure: Failure) -> FailedBecause {
    match failure {
        Failure::Rules => FailedBecause::Rules,
        Failure::Refused => FailedBecause::Refused,
        _ => FailedBecause::Other,
    }
}

pub(super) const fn why_not_saved(problem: SaveProblem) -> NotSaved {
    match problem {
        SaveProblem::Disk => NotSaved::Disk,
        _ => NotSaved::Download,
    }
}

/// The row of `job` in Recent Pictures.
pub(super) fn recent(job: &Job, picture: Option<Thumbnail>) -> RecentPicture {
    let state = match &job.state {
        JobState::Sending => RecentState::making(None),
        JobState::Making { percent } => RecentState::making(*percent),
        JobState::Finished { why: None } => RecentState::making(None),
        JobState::Finished { why: Some(SaveProblem::Disk) } => RecentState::NotSaved,
        JobState::Finished { .. } => RecentState::NotDownloaded,
        JobState::Ready { .. } => RecentState::Ready,
        JobState::FileMissing { .. } => RecentState::FileMissing,
        JobState::Failed(_) => RecentState::Failed,
        _ => RecentState::Unsure,
    };
    let at = DateTime::from_unix(job.pressed_at, TimeZone::Local);
    let row = RecentPicture::new(picture_id(&job.id), job.description.clone(), job.model_name.clone(), at, state).private(private_state(job.private));
    match picture {
        Some(picture) => row.picture(picture),
        None => row,
    }
}

/// The rows of the question, whose keys are the places in `found`.
pub(super) fn question_rows(found: &[Candidate], unnamed: &str) -> Vec<QuestionRow> {
    let row = |(at, candidate): (usize, &Candidate)| {
        let model = candidate.model_name.as_deref().unwrap_or(unnamed);
        QuestionRow::new(at.to_string(), model, DateTime::from_unix(candidate.created_at, TimeZone::Local))
    };
    found.iter().enumerate().map(row).collect()
}

/// The permission that `term` gives from `now` on.
pub(super) fn permission(term: Term, now: SystemTime) -> Permission {
    match term {
        Term::OneHour => Permission::Until(now + HOUR),
        Term::OneDay => Permission::Until(now + 24 * HOUR),
        Term::UntilTurnedOff => Permission::Always,
        _ => Permission::Once,
    }
}

/// Whether the permission has ended at `now`.
pub(super) fn is_over(permission: Permission, now: SystemTime) -> bool {
    matches!(permission, Permission::Until(end) if end <= now)
}

pub(super) fn permission_shown(permission: Option<Permission>) -> PermissionShown {
    match permission {
        Some(Permission::Until(end)) => PermissionShown::Until(DateTime::from_system(end, TimeZone::Local)),
        Some(Permission::Always) => PermissionShown::UntilTurnedOff,
        _ => PermissionShown::NotGiven,
    }
}

/// Why the record of a picture could not be kept.
pub(super) fn trouble(error: &Error) -> RecordTrouble {
    let full = std::io::Error::from(std::io::ErrorKind::StorageFull).to_string();
    let words = error.message.to_lowercase();
    let is_full = [full.as_str(), "no space left on device", "not enough space on the disk", "disk quota exceeded", "quota exceeded"];
    if is_full.iter().any(|full| words.contains(full)) { RecordTrouble::DiskFull } else { RecordTrouble::NotWritable }
}

/// Whether the error means that ArtCraft could not be reached.
pub(super) fn out_of_reach(error: &Error) -> bool {
    error.kind == ErrorKind::Network
}

/// Whether the error means that the sign-in has to be read again.
pub(super) fn signed_out(error: &Error) -> bool {
    matches!(error.kind, ErrorKind::Auth | ErrorKind::OtherAccount)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Width comes before height in the panel, as in the names of the service.
    #[test]
    fn a_wide_shape_is_not_taken_for_a_tall_one() {
        for (name, key) in [("wide_sixteen_by_nine", "16:9"), ("tall_nine_by_sixteen", "9:16")] {
            let shape = Shape::named(name).unwrap();
            assert_eq!(shape_key(shape), Some(ShapeKey::new(key)));
            assert_eq!(shape_of(&ShapeKey::new(key)), Some(shape));
        }
    }

    #[test]
    fn a_full_disk_is_told_apart_from_a_folder_that_cannot_be_written() {
        let of = |kind: std::io::ErrorKind| {
            let message = format!("couldn't write the records of pictures ({})", std::io::Error::from(kind));
            trouble(&Error::new(ErrorKind::Storage, message))
        };
        assert_eq!(of(std::io::ErrorKind::StorageFull), RecordTrouble::DiskFull);
        assert_eq!(of(std::io::ErrorKind::PermissionDenied), RecordTrouble::NotWritable);
        let system = Error::new(ErrorKind::Storage, "couldn't write the records of pictures (No space left on device (os error 28))");
        assert_eq!(trouble(&system), RecordTrouble::DiskFull);
    }

    #[test]
    fn a_permission_lasts_as_long_as_the_person_chose() {
        let now = SystemTime::UNIX_EPOCH + 1000 * HOUR;
        assert_eq!(permission(Term::ThisTime, now), Permission::Once);
        assert_eq!(permission(Term::OneHour, now), Permission::Until(now + Duration::from_secs(3600)));
        assert_eq!(permission(Term::OneDay, now), Permission::Until(now + Duration::from_secs(86_400)));
        assert_eq!(permission(Term::UntilTurnedOff, now), Permission::Always);
    }
}
