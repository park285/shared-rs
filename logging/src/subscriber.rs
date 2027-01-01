use tracing_subscriber::Registry;
use tracing_subscriber::layer::Layered;

use super::layer::JsonLayer;

pub type Subscriber = Layered<JsonLayer, Registry>;
