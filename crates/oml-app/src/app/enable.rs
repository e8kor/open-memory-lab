//! A disabled person who is not an admin is enabled again by one admin act,
//! `enable_user` (ADR-0097, note of 2026-12-08, E1 to E5; #603).

use uuid::Uuid;

use oml_domain::admin_act::AdminActState;
use oml_domain::name::Name;

use super::relink::RelinkSummary;
use super::{App, Caller};
use crate::ports::{Clock, IdGen, Scanner, Signer, WebStore};
use crate::types::AppError;

/// What an enable did (E2, E5): its act and state, the seq of its last
/// event, and the re-link back acts it began, empty while it waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserEnabled {
    pub act_id: Uuid,
    pub state: AdminActState,
    pub journal_seq: u64,
    pub relink_back: Vec<RelinkSummary>,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `POST /v2/web/users/{user}/enable {reason, relink_back?}` (E1 to E5).
    ///
    /// # Errors
    /// Not built yet.
    pub async fn enable_web_user(
        &self,
        _admin: &Caller,
        _user: &Name,
        _reason: Option<&str>,
        _relink_back: bool,
    ) -> Result<UserEnabled, AppError> {
        Err(AppError::NotFound)
    }
}
