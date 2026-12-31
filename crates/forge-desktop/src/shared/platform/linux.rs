#[cfg(feature = "helper")]
pub mod any;
#[cfg(any(feature = "helper", test))]
pub mod attention;
#[cfg(any(feature = "helper", test))]
mod choice;
#[cfg(feature = "compositor")]
mod compositor;
#[cfg(feature = "drm")]
pub mod drm;
#[cfg(feature = "hyprland")]
pub mod hyprland;
#[cfg(feature = "portal")]
pub mod portal;
#[cfg(feature = "compositor")]
mod typing;
#[cfg(feature = "video")]
#[path = "h264.rs"]
pub mod video;
#[cfg(feature = "wlroots")]
pub mod wlroots;
#[cfg(feature = "x11")]
pub mod x11;

#[cfg(feature = "helper")]
pub use chosen::Linux;

#[cfg(feature = "helper")]
mod chosen {
    use super::{
        any::Any,
        attention::{Attentive, follow},
        choice::{Method, choose},
        drm::Drm,
        hyprland::Hyprland,
        portal::Portal,
        video::Encoder,
        wlroots::Wlroots,
        x11::X11,
    };
    use crate::shared::platform::{Desktop, HelperContext, Parts, Source};
    use artisan_api::desktop::shared::EntryFailure;

    #[derive(Debug)]
    pub struct Linux;

    impl Source for Linux {
        type Observer = Any<
            <Drm as Source>::Observer,
            Attentive<<Portal as Source>::Observer>,
            Attentive<<Wlroots as Source>::Observer>,
            Attentive<<Hyprland as Source>::Observer>,
            <X11 as Source>::Observer,
        >;
        type Capture = Any<
            <Drm as Source>::Capture,
            <Portal as Source>::Capture,
            <Wlroots as Source>::Capture,
            <Hyprland as Source>::Capture,
            <X11 as Source>::Capture,
        >;
        type Input = Any<
            <Drm as Source>::Input,
            <Portal as Source>::Input,
            <Wlroots as Source>::Input,
            <Hyprland as Source>::Input,
            <X11 as Source>::Input,
        >;
        type Clipboard = Any<
            <Drm as Source>::Clipboard,
            <Portal as Source>::Clipboard,
            <Wlroots as Source>::Clipboard,
            <Hyprland as Source>::Clipboard,
            <X11 as Source>::Clipboard,
        >;
        type Consent = Any<
            <Drm as Source>::Consent,
            <Portal as Source>::Consent,
            <Wlroots as Source>::Consent,
            <Hyprland as Source>::Consent,
            <X11 as Source>::Consent,
        >;

        async fn open(context: &HelperContext) -> Result<Parts<Self>, EntryFailure> {
            let method = choose(&context.session.borrow().scene, &context.devices, |name| {
                std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
            });
            tracing::info!(?method, role = ?context.role, "share the desktop");
            Ok(match method {
                Method::Drm => {
                    let parts = Drm::open(context).await?;
                    Parts {
                        observer: Any::Drm(parts.observer),
                        capture: Any::Drm(parts.capture),
                        input: Any::Drm(parts.input),
                        clipboard: Any::Drm(parts.clipboard),
                        consent: Any::Drm(parts.consent),
                    }
                }
                Method::Portal => {
                    let parts = Portal::open(context).await?;
                    Parts {
                        observer: Any::Portal(Attentive::new(
                            parts.observer,
                            follow(&context.devices),
                        )),
                        capture: Any::Portal(parts.capture),
                        input: Any::Portal(parts.input),
                        clipboard: Any::Portal(parts.clipboard),
                        consent: Any::Portal(parts.consent),
                    }
                }
                Method::Wlroots => {
                    let parts = Wlroots::open(context).await?;
                    Parts {
                        observer: Any::Wlroots(Attentive::new(
                            parts.observer,
                            follow(&context.devices),
                        )),
                        capture: Any::Wlroots(parts.capture),
                        input: Any::Wlroots(parts.input),
                        clipboard: Any::Wlroots(parts.clipboard),
                        consent: Any::Wlroots(parts.consent),
                    }
                }
                Method::Hyprland => {
                    let parts = Hyprland::open(context).await?;
                    Parts {
                        observer: Any::Hyprland(Attentive::new(
                            parts.observer,
                            follow(&context.devices),
                        )),
                        capture: Any::Hyprland(parts.capture),
                        input: Any::Hyprland(parts.input),
                        clipboard: Any::Hyprland(parts.clipboard),
                        consent: Any::Hyprland(parts.consent),
                    }
                }
                Method::X11 => {
                    let parts = X11::open(context).await?;
                    Parts {
                        observer: Any::X11(parts.observer),
                        capture: Any::X11(parts.capture),
                        input: Any::X11(parts.input),
                        clipboard: Any::X11(parts.clipboard),
                        consent: Any::X11(parts.consent),
                    }
                }
            })
        }
    }

    impl Desktop for Linux {
        type Video = Encoder;

        fn video() -> Encoder {
            Encoder::default()
        }
    }
}
