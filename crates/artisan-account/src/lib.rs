pub mod browser;
pub mod connector;
pub mod endpoint;
mod enrollment;
mod frames;
mod ids;
mod machine_file;
mod machine_proof;
pub mod network;
mod noise;
mod pop;
pub mod relay_client;
mod signin;

pub use enrollment::{
    MachineKeyError, MachineKeypair, PairStatus, enrollment_confirm_body, enrollment_request_body,
    normalise_code, sign_enrollment_proof, verify_enrollment_proof,
};
pub use frames::{
    AuthenticateFrame, ChannelId, Frame, FrameError, FrameKind, HelloFrame, RelayErrorCode,
    RelayHop, RelayRole, ServerFrame,
};
pub use machine_file::{KeyProblem, MachineAccount, MachineFileError};
pub use machine_proof::{
    MachineProof, MachineProofError, ProofHeadersError, body_hash_hex, canonical_request,
    machine_proof_headers, sign_proof, verify_machine_proof,
};
pub use network::{
    AccountProfile, CoreMachineClient, CoreSessionClient, MachineCredential, ReachableMachine,
    SessionToken,
};
pub use noise::{ChannelCtx, InitiatorConfirm, NoiseChannel, NoiseError, NoiseFailure, Phase};
pub use pop::sign_relay_admission;

pub const PROTOCOL_VERSION: u32 = 1;
