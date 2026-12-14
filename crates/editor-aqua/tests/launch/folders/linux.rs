use super::{PanelError, selected_folder};
use ashpd::{Error, desktop::ResponseError};

#[test]
fn closing_the_chooser_dismisses_the_picker_but_a_missing_portal_still_requests_fallback() {
    for dismissal in [ResponseError::Cancelled, ResponseError::Other] {
        assert_eq!(
            selected_folder(Err(Error::Response(dismissal))).unwrap(),
            None
        );
    }
    assert!(matches!(
        selected_folder(Err(Error::NoResponse)),
        Err(PanelError::Portal(Error::NoResponse))
    ));
}
