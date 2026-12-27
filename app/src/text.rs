//! User-facing wording for typed library outcomes.
use sen::client::{desktop::assets::Failure, error::Refusal};

pub(crate) fn image_text(failure: Failure) -> &'static str {
    match failure {
        Failure::Timeout => "Image took too long to load",
        Failure::Network => "Couldn’t load this image",
        Failure::Http(404) => "Image is no longer available",
        Failure::Http(403) => "You don’t have access to this image",
        Failure::Http(500..=599) => "Image is temporarily unavailable",
        Failure::Http(_) => "Image is unavailable",
        Failure::UnsupportedHost => "Not available for this sender",
        Failure::RejectedPath => "Image is unavailable",
        Failure::TooLarge => "Image too large",
        Failure::Decode => "Couldn’t display this image",
        Failure::Cancelled => "Image loading cancelled",
    }
}

pub(crate) fn video_text(failure: Failure) -> &'static str {
    match failure {
        Failure::Timeout => "Video download stalled",
        Failure::Network => "Couldn’t download this video",
        Failure::Http(404 | 410) => "Video is no longer available",
        Failure::Http(403) => "You don’t have access to this video",
        Failure::Http(500..=599) => "Video is temporarily unavailable",
        Failure::Http(_) | Failure::RejectedPath => "Video is unavailable",
        Failure::UnsupportedHost => "Not available for this sender",
        Failure::TooLarge => "Video too large",
        Failure::Decode => "Couldn’t decrypt this video",
        Failure::Cancelled => "Video download cancelled",
    }
}

pub(crate) fn rejection(reason: &Refusal) -> String {
    match reason {
        Refusal::Server(sen::client::error::ServerRefusal::Http(code)) => {
            return format!("HTTP {code}");
        }
        Refusal::Server(sen::client::error::ServerRefusal::Gateway(code)) => {
            return format!("gateway code {code}");
        }
        Refusal::Server(sen::client::error::ServerRefusal::Talk(code)) => {
            return format!("server code {code}");
        }
        Refusal::SignedOut => "signed out",
        Refusal::Unanswered => "no answer received",
        Refusal::AppClosed => "app closed before sending",
        Refusal::Internal => "internal error",
        Refusal::FileMissing => "File missing",
    }
    .into()
}

pub(crate) fn create_failure(failure: &sen::engine::CreateFailure) -> &str {
    use sen::engine::CreateFailure;
    match failure {
        CreateFailure::InvalidSelection => "Select at least two friends to create a group.",
        CreateFailure::Local => "Couldn't create group. Try again.",
        CreateFailure::Rejected => "Couldn't create group. Try again.",
        CreateFailure::Uncertain => {
            "The group may have been created. Check your conversations before trying again."
        }
    }
}

pub(crate) fn profile_failure(action: &sen::backend::ProfileAction) -> &'static str {
    use sen::backend::ProfileAction;
    match action {
        ProfileAction::Rename { .. } => "Couldn't rename.",
        ProfileAction::EditName { .. } => "Couldn't save name.",
        ProfileAction::EditStatus { .. } => "Couldn't save status message.",
        ProfileAction::AddFriend { .. } => "Couldn't add friend.",
        ProfileAction::Mute { .. } => "Couldn't change notifications.",
        ProfileAction::Leave { .. } => "Couldn't leave group.",
    }
}

pub(crate) fn pairing_stage(stage: sen::client::pairing::Stage) -> &'static str {
    use sen::client::pairing::Stage;
    match stage {
        Stage::Authenticated => SIGNED_IN,
        Stage::Preparing => PREPARING_SIGN_IN,
        Stage::WaitingForPhone => WAITING_FOR_SCAN,
        Stage::SigningIn => SIGNING_IN,
    }
}

pub(crate) const SIGNED_IN: &str = "Signed in";
pub(crate) const SIGNING_IN: &str = "Signing in…";
pub(crate) const WAITING_FOR_SCAN: &str = "Waiting for scan…";
pub(crate) const QR_SCANNED: &str = "QR code scanned. Confirm on your phone…";
pub(crate) const WAITING_FOR_PIN: &str = "Waiting for confirmation on your phone…";
pub(crate) const PREPARING_SIGN_IN: &str = "Generating QR code…";
pub(crate) const CANCELLING_SIGN_IN: &str = "Cancelling sign-in…";

pub fn storage_failure(reason: sen::engine::StorageFailure) -> &'static str {
    use sen::engine::StorageFailure::*;
    match reason {
        Full => "Can't save messages: disk is full. New messages are shown but won't be kept.",
        ReadOnly => {
            "Can't save messages: storage is read-only. New messages are shown but won't be kept."
        }
        Permission => {
            "Can't save messages: permission denied. New messages are shown but won't be kept."
        }
        Io => "Can't save messages: disk I/O failed. New messages are shown but won't be kept.",
    }
}
pub fn sign_in_failure(reason: &sen::client::error::SignInFailure) -> String {
    use sen::client::error::SignInFailure::*;
    match reason {
        CryptoModule(path) => format!("Can't load the LINE crypto module at {}.", path.display()),
        ExtensionMissing => "LINE for Chrome crypto module not found.".into(),
        CryptoChanged { version, missing } => format!("Unsupported LINE for Chrome {version} crypto module (missing {missing})."),
        StateDirectory(path) => format!("Can't write to {}. Check folder permissions.", path.display()),
        Keyring => "Unlock your desktop keyring (KWallet or GNOME Keyring) and ensure Secret Service is running.".into(),
        Network => "Couldn't reach LINE. Check your internet connection.".into(),
        Server => "LINE rejected the sign-in request. Wait a moment before retrying.".into(),
        Phone => "Approval on your phone timed out or was declined.".into(),
        Cancelled => String::new(),
        SavedSession => "Saved session couldn't be read. Sign in to reconnect.".into(),
        LegacyChromeSession => "Saved Chrome session is no longer supported. Local history will be migrated when you sign in.".into(),
        SessionStoreMismatch => "Saved session uses a different credential store.".into(),
        SessionKeyMissing => "Unlock your keyring to access the saved session, or sign in again.".into(),
        SessionIo => "Couldn't read or write the saved session file. Check permissions and disk space.".into(),
        Expired => "The QR code or sign-in session expired.".into(),
        Internal => "Sign-in failed unexpectedly. Check the log for details.".into(),
    }
}

pub(crate) const LINK_FAILURE: &str = "Couldn't open link";

pub fn sign_out_reason(reason: &sen::client::error::SignOutReason) -> String {
    use sen::client::error::SignOutReason::*;
    match reason {
        Unavailable(reason) => sign_in_failure(reason),
        NoSession => "Sign in with LINE on your phone to connect.".into(),
        AuthenticationFailed => "Your session expired.".into(),
        NotAvailableUser => "This LINE account is unavailable.".into(),
        NotAuthorizedDevice => "This computer was signed out from LINE.".into(),
        TokenRefresh => "Your session expired and couldn't be renewed.".into(),
        IdentityChanged => "Saved session belongs to a different account.".into(),
        E2eeKeysOutdated => "Your encryption keys changed on your phone.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e2ee_keys_outdated_sign_out_reason_is_explicit() {
        let message = sign_out_reason(&sen::client::error::SignOutReason::E2eeKeysOutdated);
        assert!(!message.is_empty());
        assert!(message.to_ascii_lowercase().contains("encryption keys"));
    }

    #[test]
    fn legacy_chrome_session_message_guides_migration() {
        let message = sign_in_failure(&sen::client::error::SignInFailure::LegacyChromeSession);
        assert!(!message.to_ascii_lowercase().contains("corrupt"));
        assert!(message.to_ascii_lowercase().contains("sign in"));
        assert!(message.to_ascii_lowercase().contains("migrat"));
    }

    #[test]
    fn sign_in_failures_do_not_clash_with_button_labels() {
        use sen::client::error::SignInFailure::*;
        for reason in [
            Keyring,
            Network,
            Server,
            Phone,
            SavedSession,
            LegacyChromeSession,
            SessionStoreMismatch,
            SessionKeyMissing,
            SessionIo,
            Expired,
            Internal,
        ] {
            let message = sign_in_failure(&reason);
            assert!(
                !message.contains("Start again"),
                "clashing wording in {reason:?}: {message}"
            );
        }
    }
}
