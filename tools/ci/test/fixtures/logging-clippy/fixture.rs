use log::warn as legacy_warn;
use tracing_log::LogTracer as Bridge;
use tracing_subscriber::util::SubscriberInitExt as _;

pub fn forbidden_macros() {
    print!("fixture"); // disallowed_macros std::print
    println!("fixture"); // disallowed_macros std::println
    eprint!("fixture"); // disallowed_macros std::eprint
    eprintln!("fixture"); // disallowed_macros std::eprintln
    let _ = dbg!(1); // disallowed_macros std::dbg
    log::log!(log::Level::Info, "fixture"); // disallowed_macros log::log
    log::trace!("fixture"); // disallowed_macros log::trace
    log::debug!("fixture"); // disallowed_macros log::debug
    log::info!("fixture"); // disallowed_macros log::info
    legacy_warn!("fixture"); // disallowed_macros log::warn
    log::error!("fixture"); // disallowed_macros log::error
}

pub fn forbidden_registration() {
    let _ = log::set_logger(log::logger()); // disallowed_methods log::set_logger
    let _ = log::set_boxed_logger(Box::new(Bridge::new())); // disallowed_methods log::set_boxed_logger
    let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry()); // disallowed_methods tracing::subscriber::set_global_default
    let dispatch = tracing::Dispatch::new(tracing_subscriber::registry());
    let _ = tracing::dispatcher::set_global_default(dispatch); // disallowed_methods tracing::dispatcher::set_global_default
    let _ = Bridge::init(); // disallowed_methods tracing_log::LogTracer::init
    let _ = Bridge::init_with_filter(log::LevelFilter::Info); // disallowed_methods tracing_log::LogTracer::init_with_filter
    let _ = Bridge::builder().init(); // disallowed_methods tracing_log::log_tracer::Builder::init
    tracing_subscriber::registry().init(); // disallowed_methods tracing_subscriber::util::SubscriberInitExt::init
    let _ = tracing_subscriber::registry().try_init(); // disallowed_methods tracing_subscriber::util::SubscriberInitExt::try_init
}

pub fn permitted_event() {
    tracing::info!("fixture");
}
