use serde::{Deserialize, Serialize};
use uuid::Uuid;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPage {
  pub operation: Uuid,
  pub folder: Option<Uuid>,
  pub title: String,
  pub markdown: String,
}
impl NewPage {
  pub fn validate(&self) -> Result<(), String> {
    if self.operation.is_nil()
      || self.title.trim().is_empty()
      || self.title.len() > 1024
      || self.markdown.len() > 128 * 1024
    {
      return Err("创建操作 ID、标题或正文超出范围".into());
    }
    Ok(())
  }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateRequest {
  pub expected_user: Uuid,
  pub granted_folder: Option<Uuid>,
  pub page: NewPage,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateOutcome {
  pub view_id: Uuid,
  pub document_id: Uuid,
}
