// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Typed protected decoding by message kind: pre-check, known-field view and the
//! generated decoder in one call, for the messages named below.

use impluvium_protocol::{
    decode::{self, Diagnostic, InputLimit, ProtectedMessage},
    limits::MessageKind,
    proto::impluvium::{
        manifest::v3::{
            Chunk, Command, Entry, Header, LaunchOption, Manifest, ReleaseDescriptor, SetupStep,
        },
        signed::v1::{Envelope, Signature},
        v2::{
            BeginSessionRequest, CompleteSessionResponse, DepotEndpoint, DepotTicketClaims,
            Discovery, ErrorInfo, GameSummary, ListDevicesResponse, ListLibraryResponse,
            OpenDownloadResponse, PairingProof, PollPairingResponse, RefreshTicketResponse,
            ServerEvent, SessionProof, StartPairingRequest, VersionSummary,
        },
    },
};

fn one<M: ProtectedMessage>(bytes: &[u8], limit: InputLimit, json: bool) -> Result<(), Diagnostic> {
    if json {
        return decode::decode_json::<M>(bytes, limit).map(|_| ());
    }
    let model = decode::decode_binary::<M>(bytes, limit)?;
    // Binary input is decoded without building a projection. Both views of the
    // known fields must still lead the generated decoder to the same message.
    let projection = decode::project_binary(M::KIND, bytes, limit)?;
    let projected: M = decode::decoder_profile()
        .decode_from_slice(&projection.to_binary())
        .expect("a checked projection decodes");
    assert!(
        model == projected,
        "{:?}: direct and projected decoding differ",
        M::KIND
    );
    Ok(())
}

macro_rules! dispatch {
    ($kind:expr, $bytes:expr, $limit:expr, $json:expr; $($name:ident),* $(,)?) => {
        match $kind {
            $(MessageKind::$name => Some(one::<$name>($bytes, $limit, $json)),)*
            _ => None,
        }
    };
}

/// The result of the protected typed decoder, or `None` for a message kind
/// outside the list.
pub fn decode(
    kind: MessageKind,
    bytes: &[u8],
    limit: InputLimit,
    json: bool,
) -> Option<Result<(), Diagnostic>> {
    dispatch!(kind, bytes, limit, json;
        Manifest, ReleaseDescriptor, Header, Entry, Chunk, Command, LaunchOption, SetupStep,
        Envelope, Signature, DepotTicketClaims, SessionProof, PairingProof, ServerEvent,
        Discovery, ErrorInfo, OpenDownloadResponse, ListLibraryResponse, GameSummary,
        VersionSummary, StartPairingRequest, PollPairingResponse, BeginSessionRequest,
        CompleteSessionResponse, ListDevicesResponse, DepotEndpoint, RefreshTicketResponse)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_kinds_decode_and_others_are_skipped() {
        let limit = InputLimit::body(65_536);
        assert!(decode(MessageKind::Manifest, b"", limit, false).is_some());
        assert!(decode(MessageKind::Discovery, b"{}", limit, true).is_some());
        assert!(decode(MessageKind::Timestamp, b"", limit, false).is_none());
        let listed = MessageKind::ALL
            .iter()
            .filter(|kind| decode(**kind, b"", limit, false).is_some())
            .count();
        assert_eq!(listed, 27);
    }
}
