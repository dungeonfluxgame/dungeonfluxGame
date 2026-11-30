//! The adventure catalog as the account app receives it: one [`AdventureOption`] for each catalog
//! entry, with the title, pitch, picture and seat range the dashboard and the wizard show. The
//! hosted service and the preview fakes both map the same [`AdventureCatalog`] here.

use df_account_app::wire_campaign::{AdventureOption, ContentRating};
use df_campaign::{catalog::AdventureCatalog, records::ContentRating as CatalogRating};

use super::ports::{PortError, PortResult};

/// Where the portal serves the account app bundle. A picture's URL is this plus the bundle's
/// picture directory (`df_campaign::catalog::PUBLISHED_PICTURE_DIRECTORY`, the one value the bundle
/// build, the startup check and these URLs share) plus the picture's file name.
const BUNDLE_MOUNT: &str = "/app";

/// The rules line every adventure carries until the rules owner supplies one per adventure.
const RULES_TEXT: &str = "Plays by the fifth edition SRD 5.2.1 rules.";

/// One option per catalog entry, in the catalog's order. An entry whose seat range does not fit the
/// wire's `u8` is `Unavailable` (the catalog validates seats to at most 64, so none does).
pub fn options(catalog: &AdventureCatalog) -> PortResult<Vec<AdventureOption>> {
    let default = catalog.default_adventure();
    catalog
        .adventures()
        .iter()
        .map(|adventure| {
            Ok(AdventureOption {
                adventure_id: adventure.id.clone(),
                name: adventure.title.clone(),
                summary: adventure.pitch.clone(),
                picture_url: format!(
                    "{BUNDLE_MOUNT}/{}/{}",
                    df_campaign::catalog::PUBLISHED_PICTURE_DIRECTORY,
                    adventure.picture_file()
                ),
                min_seats: u8::try_from(adventure.seats.minimum)
                    .map_err(|_| PortError::Unavailable)?,
                max_seats: u8::try_from(adventure.seats.maximum)
                    .map_err(|_| PortError::Unavailable)?,
                is_default: adventure.id == default.id,
                // The wire has no gentle rating, so an adventure's gentle allowance is not offered.
                ratings: adventure
                    .ratings
                    .iter()
                    .filter_map(|rating| match rating {
                        CatalogRating::Gentle => None,
                        CatalogRating::Standard => Some(ContentRating::Teen),
                        CatalogRating::Mature => Some(ContentRating::Mature),
                    })
                    .collect(),
                rules_text: RULES_TEXT.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogs_picture_limit_is_the_static_servers_file_limit() {
        assert_eq!(
            df_campaign::catalog::MAXIMUM_PICTURE_BYTES,
            super::super::static_files::MAXIMUM_FILE_BYTES
        );
    }

    #[test]
    fn the_bundled_catalog_maps_to_one_option_per_adventure_with_a_served_picture() {
        let catalog = df_campaign::fakes::product_catalog();
        let options = options(&catalog).unwrap();
        assert_eq!(options.len(), catalog.adventures().len());
        assert_eq!(
            options
                .iter()
                .filter(|option| option.is_default)
                .map(|option| option.adventure_id.as_str())
                .collect::<Vec<_>>(),
            ["explore"]
        );
        let tomb = options
            .iter()
            .find(|option| option.adventure_id == "town-to-tomb")
            .unwrap();
        assert_eq!(tomb.name, "Town to Tomb");
        assert_eq!((tomb.min_seats, tomb.max_seats), (1, 2));
        assert_eq!(
            tomb.picture_url,
            "/app/assets/adventures/town-to-tomb-card.webp"
        );
        assert_eq!(tomb.ratings, [ContentRating::Mature, ContentRating::Teen]);
    }
}
