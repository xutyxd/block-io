use std::sync::Arc;

use super::HTTPRoute;

pub trait HTTPController: Send + Sync {
    fn path(&self) -> &'static str;

    fn routes(self: Arc<Self>) -> Vec<HTTPRoute>;
}
