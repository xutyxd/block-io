//! What the service does by itself from time to time: recover space, and read everything to find damages.

mod maintenance_controller;
mod maintenance_dto;
mod maintenance_service;
mod scheduled_task;
mod verification_file;

pub use maintenance_controller::MaintenanceController;
pub use maintenance_dto::{CleaningDTO, TaskDTO, VerificationDTO};
pub use maintenance_service::MaintenanceService;
pub use scheduled_task::{ScheduledTask, TaskResult, TaskState};
pub use verification_file::VerificationFile;
