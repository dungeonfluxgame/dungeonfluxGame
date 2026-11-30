//! Prints the pictures of an adventure catalog as `id<TAB>source path<TAB>published path`, one
//! line per adventure, reading the file with the service's own parser. It exits with an error when
//! the catalog does not validate or a picture is missing under the asset root, so a bundle build
//! never ships what the service would refuse at startup.
//!
//! `cargo run -p df-campaign --example catalog_assets -- <catalog file> <asset root>`

use std::{path::Path, process::ExitCode};

use df_campaign::catalog::{AdventureCatalog, PUBLISHED_PICTURE_DIRECTORY};

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let (Some(catalog), Some(root), None) = (arguments.next(), arguments.next(), arguments.next())
    else {
        eprintln!("usage: catalog_assets <catalog file> <asset root>");
        return ExitCode::from(2);
    };
    let catalog = match AdventureCatalog::load(Path::new(&catalog)) {
        Ok(catalog) => catalog,
        Err(error) => {
            eprintln!("catalog_assets: {catalog} is not a valid adventure catalog: {error:?}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = catalog.check_pictures(Path::new(&root)) {
        eprintln!("catalog_assets: {error:?}");
        return ExitCode::FAILURE;
    }
    for adventure in catalog.adventures() {
        println!(
            "{}\t{}\t{}/{}",
            adventure.picture,
            adventure.picture_source,
            PUBLISHED_PICTURE_DIRECTORY,
            adventure.picture_file()
        );
    }
    ExitCode::SUCCESS
}
