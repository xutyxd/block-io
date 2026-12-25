use std::sync::Arc;

use super::{HTTPMethod, HTTPRequest, HTTPResponse};

pub type Action = Box<dyn Fn(HTTPRequest) -> HTTPResponse + Send + Sync>;

pub struct HTTPRoute {
    pub method: HTTPMethod,
    /// After the one of its controller. `{id}` is a param
    pub path: &'static str,
    pub action: Action,
    /// It moves the content of a blob. There is a maximum of them at the same time
    pub is_transfer: bool,
}

/// Method of a controller as the action of a route, like `this.get.bind(this)`
pub fn bind<T: Send + Sync + 'static>(controller: &Arc<T>, method: fn(&T, HTTPRequest) -> HTTPResponse) -> Action {
    let controller = controller.clone();

    Box::new(move |request| method(&controller, request))
}
