use super::{PasskeyPrompt, PromptError, PromptPasskeys};
use crate::core::runtime::BoxFuture;
use artisan_account::network::passkeys::{
    Assertion, Bytes, CreationChallenge, Registration, SignInChallenge,
};
use js_sys::{Array, ArrayBuffer, Promise, Reflect, Uint8Array};
use wasm_bindgen_futures::JsFuture;
use web_sys::wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    AbortController, AuthenticatorAssertionResponse, AuthenticatorAttestationResponse,
    AuthenticatorSelectionCriteria, CredentialCreationOptions, CredentialRequestOptions,
    CredentialsContainer, DomException, PublicKeyCredential, PublicKeyCredentialCreationOptions,
    PublicKeyCredentialDescriptor, PublicKeyCredentialParameters,
    PublicKeyCredentialRequestOptions, PublicKeyCredentialRpEntity, PublicKeyCredentialType,
    PublicKeyCredentialUserEntity, UserVerificationRequirement,
};

const KEY: PublicKeyCredentialType = PublicKeyCredentialType::PublicKey;
const VERIFIED: UserVerificationRequirement = UserVerificationRequirement::Required;

struct Browser;

#[derive(Debug, thiserror::Error)]
enum BrowserError {
    #[error("the browser does not offer passkeys in this context")]
    Unavailable,
    #[error("WebAuthn rejected the operation with {name}")]
    Rejected { name: String },
    #[error("WebAuthn returned a different kind of credential")]
    Unexpected,
    #[error("the discoverable passkey omitted its user handle")]
    UserHandle,
}

impl From<BrowserError> for PromptError {
    fn from(error: BrowserError) -> Self {
        Self::System(Box::new(error))
    }
}

pub(super) fn rejected(reason: JsValue) -> PromptError {
    let Ok(error) = reason.dyn_into::<DomException>() else {
        return BrowserError::Unexpected.into();
    };
    let name = error.name();
    match name.as_str() {
        "AbortError" | "NotAllowedError" => PromptError::Dismissed,
        "InvalidStateError" => PromptError::AlreadyRegistered,
        _ => BrowserError::Rejected { name }.into(),
    }
}

fn credentials() -> Result<CredentialsContainer, PromptError> {
    let window = web_sys::window()
        .filter(web_sys::Window::is_secure_context)
        .ok_or(BrowserError::Unavailable)?;
    if !Reflect::has(&window, &"PublicKeyCredential".into()).map_err(rejected)? {
        return Err(BrowserError::Unavailable.into());
    }
    let store = window.navigator().credentials();
    if store.is_undefined() || store.is_null() {
        return Err(BrowserError::Unavailable.into());
    }
    Ok(store)
}

pub(super) fn installed() -> PasskeyPrompt {
    match credentials().and_then(|_| {
        let window = web_sys::window().ok_or(BrowserError::Unavailable)?;
        super::preview::Preview::detect(&window)
    }) {
        Ok(Some(preview)) => preview,
        Ok(None) => PasskeyPrompt::available(Browser),
        Err(error) => {
            tracing::debug!(error = %diagnostics::chain(&error), "passkeys unavailable");
            PasskeyPrompt::Unsupported
        }
    }
}

struct Prompt(AbortController);

impl Drop for Prompt {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Prompt {
    fn begin() -> Result<Self, PromptError> {
        AbortController::new().map(Self).map_err(rejected)
    }

    async fn answer(
        self,
        pending: Result<Promise, JsValue>,
    ) -> Result<PublicKeyCredential, PromptError> {
        let answer = JsFuture::from(pending.map_err(rejected)?)
            .await
            .map_err(rejected)?;
        if answer.is_null() {
            return Err(PromptError::Dismissed);
        }
        answer.dyn_into().map_err(rejected)
    }
}

fn bytes(buffer: &ArrayBuffer) -> Bytes {
    Bytes(Uint8Array::new(buffer).to_vec())
}

fn array(bytes: &Bytes) -> Uint8Array {
    Uint8Array::from(bytes.0.as_slice())
}

impl PromptPasskeys for Browser {
    fn create(
        &self,
        challenge: &CreationChallenge,
    ) -> BoxFuture<'static, Result<Registration, PromptError>> {
        let rp = PublicKeyCredentialRpEntity::new("Artisan Street");
        rp.set_id(&challenge.rp_id);
        let user = PublicKeyCredentialUserEntity::new_with_u8_array(
            &challenge.user.name,
            &challenge.user.display_name,
            &array(&challenge.user.id),
        );
        let algorithms: Array = [-7, -8, -257]
            .into_iter()
            .map(|algorithm| PublicKeyCredentialParameters::new(algorithm, KEY))
            .collect();
        let exclude: Array = challenge
            .exclude
            .iter()
            .map(|id| PublicKeyCredentialDescriptor::new_with_u8_array(&array(id), KEY))
            .collect();
        let key = PublicKeyCredentialCreationOptions::new_with_u8_array(
            &array(&challenge.challenge),
            &algorithms,
            &rp,
            &user,
        );
        key.set_exclude_credentials(&exclude);
        let selection = AuthenticatorSelectionCriteria::new();
        selection.set_resident_key("required");
        selection.set_require_resident_key(true);
        selection.set_user_verification(VERIFIED);
        key.set_authenticator_selection(&selection);
        let options = CredentialCreationOptions::new();
        options.set_public_key(&key);
        Box::pin(async move {
            let prompt = Prompt::begin()?;
            options.set_signal(&prompt.0.signal());
            let credential = prompt
                .answer(credentials()?.create_with_options(&options))
                .await?;
            let response = credential
                .response()
                .dyn_into::<AuthenticatorAttestationResponse>()
                .map_err(|value| rejected(value.into()))?;
            Ok(Registration {
                id: bytes(&credential.raw_id()),
                client_data_json: bytes(&response.client_data_json()),
                attestation_object: bytes(&response.attestation_object()),
            })
        })
    }

    fn sign(
        &self,
        challenge: &SignInChallenge,
    ) -> BoxFuture<'static, Result<Assertion, PromptError>> {
        let key =
            PublicKeyCredentialRequestOptions::new_with_u8_array(&array(&challenge.challenge));
        key.set_rp_id(&challenge.rp_id);
        key.set_user_verification(VERIFIED);
        let options = CredentialRequestOptions::new();
        options.set_public_key(&key);
        Box::pin(async move {
            let prompt = Prompt::begin()?;
            options.set_signal(&prompt.0.signal());
            let credential = prompt
                .answer(credentials()?.get_with_options(&options))
                .await?;
            let response = credential
                .response()
                .dyn_into::<AuthenticatorAssertionResponse>()
                .map_err(|value| rejected(value.into()))?;
            Ok(Assertion {
                id: bytes(&credential.raw_id()),
                client_data_json: bytes(&response.client_data_json()),
                authenticator_data: bytes(&response.authenticator_data()),
                signature: bytes(&response.signature()),
                user_handle: bytes(&response.user_handle().ok_or(BrowserError::UserHandle)?),
            })
        })
    }
}
