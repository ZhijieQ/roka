use std::sync::Arc;

use tokio::sync::Mutex;
use tokio_postgres::Client;

use crate::database_of;

pub struct Owner {
    database: String,
    there: Mutex<Option<Arc<Client>>>,
}

impl Owner {
    pub fn of(database: &str) -> Self {
        Self {
            database: database.to_owned(),
            there: Mutex::default(),
        }
    }
    pub async fn anew(&self) -> Client {
        let address = database_of::address(database_of::OWNS, &self.database);
        roka_database::single(&address).await.unwrap()
    }
    /// Made when it is first asked for, and anew where a test had it cut off.
    pub async fn connection(&self) -> Arc<Client> {
        let mut there = self.there.lock().await;
        if let Some(one) = there.as_ref().filter(|one| !one.is_closed()) {
            return one.clone();
        }
        let one = Arc::new(self.anew().await);
        *there = Some(one.clone());
        one
    }
}
