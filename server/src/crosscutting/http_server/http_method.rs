use axum::routing::MethodFilter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HTTPMethod {
    Get,
    Head,
    Post,
    Delete,
}

impl HTTPMethod {
    pub fn name(self) -> &'static str {
        match self {
            HTTPMethod::Get => "GET",
            HTTPMethod::Head => "HEAD",
            HTTPMethod::Post => "POST",
            HTTPMethod::Delete => "DELETE",
        }
    }

    pub fn filter(self) -> MethodFilter {
        match self {
            HTTPMethod::Get => MethodFilter::GET,
            HTTPMethod::Head => MethodFilter::HEAD,
            HTTPMethod::Post => MethodFilter::POST,
            HTTPMethod::Delete => MethodFilter::DELETE,
        }
    }
}
