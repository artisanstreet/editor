use super::*;

fn offered(mimes: &[&str]) -> Vec<String> {
    mimes.iter().map(|mime| (*mime).to_owned()).collect()
}

#[test]
fn an_image_copied_from_a_browser_is_read_as_an_image() {
    let mimes = offered(&["text/html", "image/jpeg", "image/png"]);
    assert_eq!(choose(&mimes), Some((Kind::Image, "image/png")));
}

#[test]
fn text_wins_over_its_picture() {
    let mimes = offered(&["image/png", "text/plain", "text/plain;charset=UTF-8"]);
    assert_eq!(
        choose(&mimes),
        Some((Kind::Text, "text/plain;charset=UTF-8"))
    );
    assert_eq!(choose(&offered(&["application/x-files"])), None);
}

#[test]
fn a_copied_photo_becomes_a_png() {
    let mut jpeg = Vec::new();
    image::RgbImage::from_pixel(4, 3, image::Rgb([200, 20, 20]))
        .write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
        .unwrap();
    let ClipboardItem::Png(png) = receive(Kind::Image, jpeg).unwrap() else {
        panic!("a photo is an image");
    };
    let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (4, 3));
}

#[tokio::test]
async fn an_app_that_sends_too_much_text_is_cut_off() {
    let (receiver, sender) = rustix::pipe::pipe_with(
        rustix::pipe::PipeFlags::CLOEXEC | rustix::pipe::PipeFlags::NONBLOCK,
    )
    .unwrap();
    let writer = tokio::spawn(async move {
        let mut sender = pipe::Sender::from_owned_fd(sender).unwrap();
        sender.write_all(&vec![b'a'; TEXT_LIMIT + 10]).await
    });
    assert_eq!(
        drain(Kind::Text, receiver).await,
        Err(ClipboardFailure::TooLarge)
    );
    drop(writer);
}
