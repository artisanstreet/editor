use editor_assets::art::displayed;
use editor_core::Artwork;

#[must_use]
pub const fn picture(artwork: Artwork) -> &'static [u8] {
    match artwork {
        Artwork::CherryBlossom => displayed::CHERRY_BLOSSOM,
    }
}
