use editor_assets::art::displayed;
use editor_core::Artwork;

#[must_use]
pub const fn files(artwork: Artwork) -> &'static displayed::Artwork {
    match artwork {
        Artwork::BridalProcession => &displayed::BRIDAL_PROCESSION,
        Artwork::Stalheim => &displayed::STALHEIM,
        Artwork::DresdenByMoonlight => &displayed::DRESDEN_BY_MOONLIGHT,
        Artwork::Shipwreck => &displayed::SHIPWRECK,
        Artwork::SognefjordWinter => &displayed::SOGNEFJORD_WINTER,
        Artwork::Labrofossen => &displayed::LABROFOSSEN,
        Artwork::Grindelwald => &displayed::GRINDELWALD,
        Artwork::Nordkapp => &displayed::NORDKAPP,
        Artwork::Lighthouse => &displayed::LIGHTHOUSE,
        Artwork::DyingForest => &displayed::DYING_FOREST,
        Artwork::Moonlight => &displayed::MOONLIGHT,
        Artwork::Wanderer => &displayed::WANDERER,
        Artwork::MonkByTheSea => &displayed::MONK_BY_THE_SEA,
        Artwork::SeaOfIce => &displayed::SEA_OF_ICE,
        Artwork::NinthWave => &displayed::NINTH_WAVE,
        Artwork::Tyssedal => &displayed::TYSSEDAL,
        Artwork::Sorfjorden => &displayed::SORFJORDEN,
        Artwork::GreatWave => &displayed::GREAT_WAVE,
        Artwork::Tetons => &displayed::TETONS,
        Artwork::CathedralRock => &displayed::CATHEDRAL_ROCK,
    }
}
