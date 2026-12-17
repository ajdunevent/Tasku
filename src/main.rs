mod ui;

use gettextrs::gettext;
use gtk::gio;

use tasku::config::RESOURCES_FILE;

fn main() -> glib::ExitCode {
    tasku::init_logging();
    tasku::init_gettext();
    glib::set_application_name(&gettext("Tasku"));

    let resources = gio::Resource::load(RESOURCES_FILE).expect("Could not load resources");
    gio::resources_register(&resources);

    ui::application::run()
}
