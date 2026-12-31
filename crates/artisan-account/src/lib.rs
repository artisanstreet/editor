pub mod browser;
pub mod connector;
pub mod endpoint;
mod enrollment;
mod frames;
mod ids;
mod machine_file;
mod machine_proof;
mod ml_dsa;
pub mod network;
mod noise;
mod pop;
#[cfg(not(target_arch = "wasm32"))]
pub mod punch;
pub mod relay_client;
pub mod remote;
mod session_credential;
mod signin;
#[cfg(not(target_arch = "wasm32"))]
pub mod stun;

pub use enrollment::{
    MachineKeyError, MachineKeypair, PairStatus, TicketKey, enrollment_confirm_body,
    enrollment_request_body, normalise_code, sign_enrollment_proof, verify_enrollment_proof,
};
pub use frames::{
    AuthenticateFrame, ChannelId, DirectTicketHash, Frame, FrameError, FrameKind, HelloFrame,
    RelayErrorCode, RelayHop, RelayRole, ServerFrame,
};
pub use machine_file::{KeyProblem, MachineAccount, MachineFileError};
pub use machine_proof::{
    MachineProof, MachineProofError, ProofHeadersError, machine_proof_headers, verify_machine_proof,
};
pub use ml_dsa::{MlDsaKey, MlDsaKeyError, MlDsaPair, MlDsaRegistration};
#[cfg(not(target_arch = "wasm32"))]
pub use network::RemoteRedeemed;
pub use network::{
    AccountProfile, CoreMachineClient, CoreSessionClient, MachineCredential, ReachableMachine,
    SessionToken,
};
pub use noise::{
    Attestation, ChannelCtx, ForgeKeys, InitiatorConfirm, KeyExchange, NoiseChannel, NoiseError,
    NoiseFailure, Phase,
};
pub use pop::sign_relay_admission;
pub use remote::{AUTH_ORIGIN, RemoteSignIn};
pub use session_credential::SessionCredential;

pub const PROTOCOL_VERSION: u32 = 1;
