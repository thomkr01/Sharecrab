//! Sign-ins, kept in the desktop's own password store (Secret Service). There
//! is no other place for them: without a store, nothing is kept.

use anyhow::{Context, Result};
use futures_lite::future::block_on;
use oo7::dbus::{Collection, Item, Service};

use super::{portal, session};

use crate::{Can, NoStore};

pub fn can() -> Can {
    if session().is_some() && block_on(portal::offered("org.freedesktop.secrets")) {
        Can::Yes
    } else {
        Can::No
    }
}

/// The person's store, as it is. `None` when they never made one, so that
/// looking for a secret does not ask them to make one.
async fn existing(service: &Service) -> Result<Option<Collection>> {
    Ok(service.with_alias("default").await?)
}

async fn service() -> Result<Service> {
    Ok(Service::new().await.map_err(|error| {
        log::info!("no password store: {error}");
        NoStore
    })?)
}

/// The desktop asks the person for the store's password.
async fn unlock(store: &Collection) -> Result<()> {
    if store.is_locked().await? {
        store.unlock(None).await?;
    }
    Ok(())
}

async fn find(store: &Collection, name: Option<&str>) -> Result<Vec<Item>> {
    let mut wanted = vec![("application", crate::APP_ID)];
    wanted.extend(name.map(|name| ("name", name)));
    let found = store.search_items(&wanted).await?;
    Ok(found)
}

/// Keeps `secret` under `name`, or forgets it with `None`. Fails with
/// [`NoStore`] on a desktop without a password store. Can wait for the person:
/// the desktop asks for the password of a closed store, or to make one.
pub fn keep(name: &str, secret: Option<&str>) -> Result<()> {
    block_on(async {
        let service = service().await?;
        let Some(secret) = secret else {
            forget(&service, Some(name)).await?;
            return Ok(());
        };
        let store = service.default_collection().await?;
        unlock(&store).await?;
        let label = format!("Sharecrab/{name}");
        let names = [("application", crate::APP_ID), ("name", name)];
        store
            .create_item(&label, &names, secret, true, None)
            .await
            .context("the password store did not keep the sign-in")?;
        Ok(())
    })
}

/// A secret kept with [`keep`]. `None` when there is none under this name.
/// Can wait for the person.
pub fn kept(name: &str) -> Result<Option<String>> {
    block_on(async {
        let service = service().await?;
        let Some(store) = existing(&service).await? else {
            return Ok(None);
        };
        // A closed store still lists what it holds, so it is opened only for
        // a secret that is there.
        let Some(item) = find(&store, Some(name)).await?.into_iter().next() else {
            return Ok(None);
        };
        unlock(&store).await?;
        if item.is_locked().await? {
            item.unlock(None).await?;
        }
        let secret = item.secret().await?;
        Ok(Some(String::from_utf8(secret.to_vec())?))
    })
}

/// Whether there is a secret under this name. Never asks the person: a closed
/// store tells it too.
pub fn has(name: &str) -> Result<bool> {
    block_on(async {
        let service = service().await?;
        match existing(&service).await? {
            Some(store) => Ok(!find(&store, Some(name)).await?.is_empty()),
            None => Ok(false),
        }
    })
}

/// How many secrets were there.
async fn forget(service: &Service, name: Option<&str>) -> Result<usize> {
    let Some(store) = existing(service).await? else {
        return Ok(0);
    };
    let items = find(&store, name).await?;
    if !items.is_empty() {
        unlock(&store).await?;
    }
    for item in &items {
        item.delete(None).await?;
    }
    Ok(items.len())
}

/// Forgets every secret of Sharecrab. How many there were. Can wait for the
/// person, but only if there is something to forget.
pub fn forget_all() -> Result<usize> {
    block_on(async { forget(&service().await?, None).await })
}
