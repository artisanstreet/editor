pub const MOUNTAIN: &[u8] = include_bytes!("../art/mountain.png");

pub mod displayed {
    #[derive(Clone, Copy, Debug)]
    pub struct Artwork {
        pub picture: &'static [u8],
        pub thumbnail: &'static [u8],
    }

    pub const BRIDAL_PROCESSION: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/bridal-procession.jpg"),
        thumbnail: include_bytes!("../art/displayed/bridal-procession-thumb.jpg"),
    };
    pub const STALHEIM: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/stalheim.jpg"),
        thumbnail: include_bytes!("../art/displayed/stalheim-thumb.jpg"),
    };
    pub const DRESDEN_BY_MOONLIGHT: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/dresden-by-moonlight.jpg"),
        thumbnail: include_bytes!("../art/displayed/dresden-by-moonlight-thumb.jpg"),
    };
    pub const SHIPWRECK: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/shipwreck.jpg"),
        thumbnail: include_bytes!("../art/displayed/shipwreck-thumb.jpg"),
    };
    pub const SOGNEFJORD_WINTER: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/sognefjord-winter.jpg"),
        thumbnail: include_bytes!("../art/displayed/sognefjord-winter-thumb.jpg"),
    };
    pub const LABROFOSSEN: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/labrofossen.jpg"),
        thumbnail: include_bytes!("../art/displayed/labrofossen-thumb.jpg"),
    };
    pub const GRINDELWALD: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/grindelwald.jpg"),
        thumbnail: include_bytes!("../art/displayed/grindelwald-thumb.jpg"),
    };
    pub const NORDKAPP: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/nordkapp.jpg"),
        thumbnail: include_bytes!("../art/displayed/nordkapp-thumb.jpg"),
    };
    pub const LIGHTHOUSE: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/lighthouse.jpg"),
        thumbnail: include_bytes!("../art/displayed/lighthouse-thumb.jpg"),
    };
    pub const DYING_FOREST: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/dying-forest.jpg"),
        thumbnail: include_bytes!("../art/displayed/dying-forest-thumb.jpg"),
    };
    pub const MOONLIGHT: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/moonlight.jpg"),
        thumbnail: include_bytes!("../art/displayed/moonlight-thumb.jpg"),
    };
    pub const WANDERER: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/wanderer.jpg"),
        thumbnail: include_bytes!("../art/displayed/wanderer-thumb.jpg"),
    };
    pub const MONK_BY_THE_SEA: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/monk-by-the-sea.jpg"),
        thumbnail: include_bytes!("../art/displayed/monk-by-the-sea-thumb.jpg"),
    };
    pub const SEA_OF_ICE: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/sea-of-ice.jpg"),
        thumbnail: include_bytes!("../art/displayed/sea-of-ice-thumb.jpg"),
    };
    pub const NINTH_WAVE: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/ninth-wave.jpg"),
        thumbnail: include_bytes!("../art/displayed/ninth-wave-thumb.jpg"),
    };
    pub const TYSSEDAL: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/tyssedal.jpg"),
        thumbnail: include_bytes!("../art/displayed/tyssedal-thumb.jpg"),
    };
    pub const SORFJORDEN: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/sorfjorden.jpg"),
        thumbnail: include_bytes!("../art/displayed/sorfjorden-thumb.jpg"),
    };
    pub const GREAT_WAVE: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/great-wave.jpg"),
        thumbnail: include_bytes!("../art/displayed/great-wave-thumb.jpg"),
    };
    pub const TETONS: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/tetons.jpg"),
        thumbnail: include_bytes!("../art/displayed/tetons-thumb.jpg"),
    };
    pub const CATHEDRAL_ROCK: Artwork = Artwork {
        picture: include_bytes!("../art/displayed/cathedral-rock.jpg"),
        thumbnail: include_bytes!("../art/displayed/cathedral-rock-thumb.jpg"),
    };
}
