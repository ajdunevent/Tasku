fn main() -> glib::ExitCode {
    tasku::init_logging();
    tasku::init_gettext();
    glib::set_application_name(&gettextrs::gettext("Tasku"));
    tasku::service::run()
}
