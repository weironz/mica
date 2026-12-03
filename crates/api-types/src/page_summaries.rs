//! Shared page-summary projection, ordering and cursor semantics for server and offline mirrors.
use crate::View;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
  cmp::Ordering,
  collections::{HashMap, HashSet},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
  Title,
  Created,
  #[default]
  Modified,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateField {
  Created,
  #[default]
  Modified,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
  pub folder: Option<Uuid>,
  pub page_id: Option<Uuid>,
  pub title_contains: String,
  pub sort: Sort,
  pub descending: bool,
  pub date_field: DateField,
  pub from: Option<DateTime<Utc>>,
  pub until: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct PageSummary {
  pub id: Uuid,
  pub title: String,
  pub created_at: Option<DateTime<Utc>>,
  pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
  workspace: Uuid,
  granted_folder: Option<Uuid>,
  filter: Filter,
  after: PageSummary,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Query {
  #[serde(default)]
  pub filter: Filter,
  #[serde(default = "default_limit")]
  pub limit: usize,
  #[serde(default)]
  pub cursor: Option<Cursor>,
}

const fn default_limit() -> usize {
  50
}
impl Default for Query {
  fn default() -> Self {
    Self {
      filter: Filter::default(),
      limit: default_limit(),
      cursor: None,
    }
  }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
  pub items: Vec<PageSummary>,
  pub next: Option<Cursor>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
  /// Identity expected by the client when it dispatched this request. The
  /// HTTP session is independently authenticated by the server.
  pub expected_user: Uuid,
  pub granted_folder: Option<Uuid>,
  pub query: Query,
}

impl Query {
  pub fn validate(&self, workspace: Uuid, granted_folder: Option<Uuid>) -> Result<(), String> {
    if !(1..=200).contains(&self.limit) {
      return Err("limit must be in 1..=200".into());
    }
    if self.filter.title_contains.len() > 1024 {
      return Err("title filter is too long".into());
    }
    if self
      .filter
      .from
      .zip(self.filter.until)
      .is_some_and(|(from, until)| from >= until)
    {
      return Err("date range must be non-empty".into());
    }
    if self.cursor.as_ref().is_some_and(|c| {
      c.workspace != workspace || c.granted_folder != granted_folder || c.filter != self.filter
    }) {
      return Err("cursor belongs to a different workspace, folder grant or filter".into());
    }
    Ok(())
  }

  pub fn after(&self) -> Option<&PageSummary> {
    self.cursor.as_ref().map(|c| &c.after)
  }
  /// Input is in query order and may include one extra row from the database.
  pub fn finish_page(
    &self,
    workspace: Uuid,
    granted_folder: Option<Uuid>,
    mut items: Vec<PageSummary>,
    more: bool,
  ) -> Page {
    items.truncate(self.limit);
    let next = if more {
      items.last().cloned().map(|after| Cursor {
        workspace,
        granted_folder,
        filter: self.filter.clone(),
        after,
      })
    } else {
      None
    };
    Page { items, next }
  }

  /// Root-first traversal excludes historical orphaned, cyclic or deleted subtrees.
  /// An authorized folder and requested nested folder are independent constraints.
  pub fn project(
    &self,
    workspace: Uuid,
    granted_folder: Option<Uuid>,
    views: &[View],
  ) -> Result<Page, String> {
    self.validate(workspace, granted_folder)?;
    let mut children: HashMap<Option<Uuid>, Vec<&View>> = HashMap::new();
    for v in views
      .iter()
      .filter(|v| v.workspace_id == workspace && !v.is_deleted)
    {
      children.entry(v.parent_view_id).or_default().push(v);
    }
    let f = &self.filter;
    let mut stack = vec![(None, granted_folder.is_none(), f.folder.is_none())];
    let mut visited = HashSet::new();
    let mut items = Vec::new();
    while let Some((parent, allowed, requested)) = stack.pop() {
      for &view in children.get(&parent).into_iter().flatten() {
        if !visited.insert(view.id) {
          continue;
        }
        if view.object_type == "folder" {
          stack.push((
            Some(view.id),
            allowed || Some(view.id) == granted_folder,
            requested || Some(view.id) == f.folder,
          ));
          continue;
        }
        if view.object_type != "document"
          || !allowed
          || !requested
          || f.page_id.is_some_and(|id| id != view.id)
          || !view.name.contains(&f.title_contains)
        {
          continue;
        }
        let date = |dt| (dt != DateTime::<Utc>::UNIX_EPOCH).then_some(dt);
        let item = PageSummary {
          id: view.id,
          title: view.name.clone(),
          created_at: date(view.created_at),
          updated_at: date(view.updated_at),
        };
        let range_date = match f.date_field {
          DateField::Created => item.created_at,
          DateField::Modified => item.updated_at,
        };
        if f
          .from
          .is_some_and(|from| range_date.is_none_or(|dt| dt < from))
          || f
            .until
            .is_some_and(|until| range_date.is_none_or(|dt| dt >= until))
        {
          continue;
        }
        if self
          .cursor
          .as_ref()
          .is_none_or(|c| f.compare(&item, &c.after).is_gt())
        {
          items.push(item);
        }
      }
    }
    let more = items.len() > self.limit;
    if more {
      items.select_nth_unstable_by(self.limit, |a, b| f.compare(a, b));
      items.truncate(self.limit);
    }
    items.sort_unstable_by(|a, b| f.compare(a, b));
    Ok(self.finish_page(workspace, granted_folder, items, more))
  }
}

impl Filter {
  fn compare(&self, a: &PageSummary, b: &PageSummary) -> Ordering {
    let direction = |o: Ordering| if self.descending { o.reverse() } else { o };
    let cmp_date = |a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>| match (a, b) {
      (Some(a), Some(b)) => direction(a.cmp(&b)),
      (None, Some(_)) => Ordering::Greater,
      (Some(_), None) => Ordering::Less,
      (None, None) => Ordering::Equal,
    };
    match self.sort {
      Sort::Title => direction(a.title.cmp(&b.title)),
      Sort::Created => cmp_date(a.created_at, b.created_at),
      Sort::Modified => cmp_date(a.updated_at, b.updated_at),
    }
    .then_with(|| a.id.cmp(&b.id))
  }
}
