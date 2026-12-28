//! A person for the tests of what needs a sign-in: signed in or not, without a service, a browser or a password storage.

use craft::artcraft_account::{Account as Person, Clock};

use super::*;

/// A shared sign-in that lists one account, or none, and keeps nothing.
struct Listed(bool);

impl SignInStore for Listed {
    fn get(&self) -> Result<Option<SavedSignIn>, Error> {
        Ok(self.0.then(|| SavedSignIn::new(Person::new("user_1", "mira"), Secret::new("a-session"))))
    }

    fn set(&self, _: &SavedSignIn) -> Result<(), Error> {
        Ok(())
    }

    fn delete(&self) -> Result<(), Error> {
        Ok(())
    }

    fn exclusive(&self, work: &mut dyn FnMut()) -> Result<(), Error> {
        work();
        Ok(())
    }
}

impl SharedSignIn for Listed {
    fn usable(&self) -> Result<(), Error> {
        Ok(())
    }

    fn listed(&self) -> Result<Option<ListedAccount>, Error> {
        Ok(self.0.then(mira))
    }
}

/// The account on the list.
fn mira() -> ListedAccount {
    ListedAccount { id: "user_1".into(), name: "mira".into(), sign_in: 0 }
}

/// Time that does not move.
struct Still;

impl Clock for Still {
    fn now(&self) -> Duration {
        Duration::ZERO
    }

    fn pause(&self, _: Duration, _: Option<&CancelToken>) {}
}

/// Gives `app` a sign-in that lists one account, or none, which the window has not read yet. Its service answers
/// nothing.
pub(crate) fn unread(app: &mut VectorcraftApp, listed: bool) {
    // Port 9 discards, and nothing here connects.
    let mut config = AccountConfig::new("http://127.0.0.1:9");
    config.clock = Arc::new(Still);
    app.services.artcraft = Some(ArtCraftHost {
        account: ArtCraftAccount::new(config).unwrap(),
        store: Arc::new(Listed(listed)),
        open_page: Arc::new(|_| panic!("no test opens the browser")),
        installation: Installation::Shared,
        folders: None,
    });
    app.artcraft_account.account = None;
}

/// Gives `app` a person who is signed in, or a window that knows that nobody is.
pub(crate) fn person(app: &mut VectorcraftApp, signed_in: bool) {
    unread(app, signed_in);
    app.artcraft_account.account = Some(if signed_in {
        Account::SignedIn(SignedIn::new(AccountName::new("mira").unwrap(), Balance::Known(12)))
    } else {
        Account::SignedOut(SignedOut::ByChoice)
    });
    app.artcraft_account.on_list = signed_in.then(mira);
}

/// Another Craft app signs somebody in, or out: the shared list changes, and the window has not looked at it.
pub(crate) fn elsewhere(app: &mut VectorcraftApp, signed_in: bool) {
    app.services.artcraft.as_mut().unwrap().store = Arc::new(Listed(signed_in));
}
