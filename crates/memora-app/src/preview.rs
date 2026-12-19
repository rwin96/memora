//! Larger image preview.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use memora_core::{ImageMeta, text};

pub fn open(parent: &impl IsA<gtk::Widget>, meta: &ImageMeta, on_copy: impl Fn() + 'static) {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::ScaleDown)
        .vexpand(true)
        .hexpand(true)
        .build();
    picture.update_property(&[gtk::accessible::Property::Label("Image preview")]);
    let spinner = gtk::Spinner::builder()
        .spinning(true)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&spinner, Some("loading"));
    stack.add_named(&picture, Some("image"));
    let failed = adw::StatusPage::builder()
        .icon_name("image-missing-symbolic")
        .title("Can't show this image")
        .description("It can still be copied.")
        .build();
    stack.add_named(&failed, Some("failed"));

    let mut caption = Vec::new();
    if let (Some(w), Some(h)) = (meta.width, meta.height) {
        caption.push(format!("{w} × {h}"));
    }
    caption.push(meta.mime_type.trim_start_matches("image/").to_uppercase());
    caption.push(text::format_size(meta.file_size));
    let caption = gtk::Label::builder()
        .label(caption.join(" · "))
        .margin_top(6)
        .margin_bottom(12)
        .build();
    caption.add_css_class("dim-label");

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_start(12)
        .margin_end(12)
        .build();
    body.append(&stack);
    body.append(&caption);

    let copy = gtk::Button::with_mnemonic("_Copy");
    copy.add_css_class("suggested-action");
    copy.set_tooltip_text(Some("Copy to the clipboard (Enter)"));
    let header = adw::HeaderBar::new();
    header.pack_end(&copy);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&body));
    let dialog = adw::Dialog::builder()
        .title("Image")
        .content_width(720)
        .content_height(520)
        .child(&toolbar)
        .default_widget(&copy)
        .focus_widget(&copy)
        .build();

    let on_copy = std::rc::Rc::new(on_copy);
    let (d, c) = (dialog.clone(), on_copy.clone());
    copy.connect_clicked(move |_| {
        d.force_close();
        c();
    });

    // Decoding a large image off the UI thread.
    let path = meta.path.clone();
    let job = gio::spawn_blocking(move || gdk::Texture::from_filename(&path));
    glib::spawn_future_local(async move {
        match job.await {
            Ok(Ok(texture)) => {
                picture.set_paintable(Some(&texture));
                stack.set_visible_child_name("image");
            }
            _ => stack.set_visible_child_name("failed"),
        }
    });
    dialog.present(Some(parent));
}
