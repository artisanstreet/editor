use editor_assets::art::displayed;
use editor_core::Artwork;

#[must_use]
pub const fn picture(artwork: Artwork) -> &'static [u8] {
    match artwork {
        Artwork::CherryBlossom => displayed::CHERRY_BLOSSOM,
        Artwork::Swallows => displayed::SWALLOWS,
        Artwork::Koi => displayed::KOI,
        Artwork::Heron => displayed::HERON,
        Artwork::Jellyfish => displayed::JELLYFISH,
    }
}
