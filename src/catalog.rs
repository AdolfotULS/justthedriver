use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail, ensure};
use quick_xml::{Reader, events::Event};
use serde::Deserialize;
use ureq::{
    Agent,
    http::Uri,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

use crate::{gpu, manifest::attribute, progress::Progress, signature, storage};

const PRODUCTS_URL: &str = "https://www.nvidia.com/Download/API/lookupValueSearch.aspx?TypeID=3";
const SERIES_URL: &str = "https://www.nvidia.com/Download/API/lookupValueSearch.aspx?TypeID=2";
const DATA_CENTER: &str = "7";
const NOTEBOOK: &str = "Notebook";
const DRIVERS_URL: &str =
    "https://gfwsl.geforce.com/services_toolkit/services/com/nvidia/services/AjaxDriverService.php";
/// Where this program publishes its versions.
pub const REPOSITORY: &str = "AdolfotULS/justthedriver";
const WINDOWS_10_ID: &str = "57";
const WINDOWS_11_ID: &str = "135";
const MAX_LIST_BYTES: u64 = 16 << 20;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Driver {
    pub version: String,
    #[serde(rename = "DownloadURL")]
    pub download_url: String,
    pub release_date_time: String,
    #[serde(rename = "DetailsURL", default)]
    pub details_url: String,
}

#[derive(Deserialize)]
struct LookupResponse {
    #[serde(rename = "Success")]
    success: String,
    #[serde(rename = "IDS", default)]
    entries: Vec<serde_json::Value>,
}

/// A card in the list of NVIDIA. Some names are repeated with different IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub name: String,
    /// Group that NVIDIA puts it in. For a repeated name, it is the difference.
    pub series: String,
    /// The same card for servers has other drivers.
    pub data_center: bool,
}

impl Product {
    pub fn is_laptop(&self) -> bool {
        gpu::is_laptop(&self.name) || self.series.contains(NOTEBOOK)
    }
}

/// A line of the NVIDIA lists, of cards or of series.
struct Entry {
    id: String,
    name: String,
    /// ID of the group that has it.
    group: String,
}

pub struct Catalog {
    agent: Agent,
}

impl Driver {
    /// Name of the package without its extension.
    pub fn package(&self) -> &str {
        let name = self.download_url.rsplit('/').next().unwrap_or_default();
        name.trim_end_matches(".exe")
    }
}

impl Default for Catalog {
    fn default() -> Self {
        Self::new()
    }
}

impl Catalog {
    pub fn new() -> Self {
        let config = Agent::config_builder()
            .user_agent(concat!(
                env!("CARGO_PKG_NAME"),
                "/",
                env!("CARGO_PKG_VERSION")
            ))
            .https_only(true)
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            // Without this, a connection that dies in a download waits forever.
            .timeout_per_read(Some(Duration::from_secs(30)))
            .build();
        Self {
            agent: config.into(),
        }
    }

    /// Every card in the NVIDIA list.
    pub fn products(&self) -> Result<Vec<Product>> {
        let cards = self
            .get_text(PRODUCTS_URL)
            .context("could not get the NVIDIA product list; check your connection")?;
        let series = self
            .get_text(SERIES_URL)
            .context("could not get the NVIDIA series list; check your connection")?;
        Ok(with_series(parse_list(&cards)?, &parse_list(&series)?))
    }

    /// The newest published version of this program.
    pub fn program_version(&self) -> Result<String> {
        #[derive(Deserialize)]
        struct Release {
            tag_name: String,
        }
        let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
        let release: Release = serde_json::from_str(&self.get_text(&url)?)?;
        Ok(release.tag_name.trim_start_matches('v').to_owned())
    }

    /// `portable` is the kind of the computer with the card, if it is known.
    pub fn product_id(&self, gpu_name: &str, portable: Option<bool>) -> Result<String> {
        let mut found = find_products(self.products()?, gpu_name);
        if let (2.., Some(portable)) = (found.len(), portable) {
            found = for_computer(found, portable);
        }
        let ids: Vec<_> = found.into_iter().map(|product| product.id).collect();
        match ids.as_slice() {
            [id] => Ok(id.clone()),
            [] => bail!(
                "NVIDIA does not list {gpu_name:?}; choose another card or use a downloaded package"
            ),
            _ => bail!(
                "NVIDIA lists {gpu_name:?} with several IDs ({}); choose one of them or use a downloaded package",
                ids.join(", ")
            ),
        }
    }

    pub fn drivers(
        &self,
        product_id: &str,
        windows_11: bool,
        studio: bool,
        limit: u8,
    ) -> Result<Vec<Driver>> {
        ensure!(
            product_id.bytes().all(|byte| byte.is_ascii_digit()),
            "the product ID must be a number"
        );
        let os = if windows_11 {
            WINDOWS_11_ID
        } else {
            WINDOWS_10_ID
        };
        // The service returns no Studio drivers when the WHQL filter is on.
        let (studio_flag, whql_flag) = if studio { (1, 0) } else { (0, 1) };
        let url = format!(
            "{DRIVERS_URL}?func=DriverManualLookup&pfid={product_id}&osID={os}&languageCode=1033\
             &isWHQL={whql_flag}&dch=1&upCRD={studio_flag}&numberOfResults={limit}"
        );
        let body = self
            .get_text(&url)
            .context("could not get the NVIDIA driver list; check your connection")?;
        parse_drivers(&body)
    }

    pub fn download(
        &self,
        driver: &Driver,
        directory: &Path,
        progress: &Progress,
    ) -> Result<PathBuf> {
        let file_name = trusted_file_name(&driver.download_url)?;
        let target = directory.join(&file_name);
        let mut response = self
            .agent
            .get(&driver.download_url)
            .call()
            .context("could not download the driver; check your connection")?;
        let total: u64 = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .context("the server did not report the file size")?;
        if is_complete(&target, total) {
            return Ok(target);
        }
        progress.start("Downloading the NVIDIA driver", total);
        progress.detail(&file_name);
        fs::create_dir_all(directory)?;
        storage::remove_stale(directory, SystemTime::now());
        storage::ensure_space(directory, total)?;
        let mut partial = tempfile::Builder::new()
            .prefix(&format!("{}download-", crate::storage::UNFINISHED))
            .tempfile_in(directory)?;
        let received = progress
            .copy(&mut response.body_mut().as_reader(), partial.as_file_mut())
            .context(
                "the download did not finish; check your connection and the free space, \
                 and try again",
            )?;
        ensure!(
            received == total,
            "incomplete download: {received} of {total} bytes; check your connection and try again"
        );
        partial
            .persist(&target)
            .with_context(|| format!("could not save {}", target.display()))?;
        Ok(target)
    }

    fn get_text(&self, url: &str) -> Result<String> {
        let mut response = self.agent.get(url).call()?;
        Ok(response
            .body_mut()
            .with_config()
            .limit(MAX_LIST_BYTES)
            .read_to_string()?)
    }
}

/// A damaged file can have the right size. It is downloaded again instead of failing every time.
fn is_complete(file: &Path, bytes: u64) -> bool {
    fs::metadata(file).is_ok_and(|existing| existing.len() == bytes)
        && signature::verify_nvidia(file).is_ok()
}

pub fn trusted_file_name(url: &str) -> Result<String> {
    let uri: Uri = url.parse().context("NVIDIA returned an invalid address")?;
    let host = uri.host().unwrap_or_default();
    ensure!(
        uri.scheme_str() == Some("https") && host.ends_with(".nvidia.com"),
        "the download does not point to an NVIDIA server: {url}"
    );
    let name = uri.path().rsplit('/').next().unwrap_or_default();
    let safe = name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
    ensure!(
        safe && name.ends_with(".exe"),
        "unexpected file name: {name}"
    );
    Ok(name.to_owned())
}

fn normalized(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    lower.strip_prefix("nvidia ").unwrap_or(&lower).to_owned()
}

fn find_products(mut products: Vec<Product>, gpu_name: &str) -> Vec<Product> {
    let wanted = normalized(gpu_name);
    products.retain(|product| normalized(&product.name) == wanted);
    products
}

/// NVIDIA lists some cards once for each kind of computer, with different drivers.
fn for_computer(products: Vec<Product>, portable: bool) -> Vec<Product> {
    let fits = |product: &&Product| {
        !product.series.is_empty()
            && !product.data_center
            && !product.series.contains("Blade")
            && product.series.contains(NOTEBOOK) == portable
    };
    let fitting: Vec<_> = products.iter().filter(fits).cloned().collect();
    if fitting.is_empty() {
        products
    } else {
        fitting
    }
}

/// Some old cards have no series.
fn with_series(cards: Vec<Entry>, series: &[Entry]) -> Vec<Product> {
    let product = |card: Entry| {
        let series = series.iter().find(|series| series.id == card.group);
        Product {
            id: card.id,
            name: card.name,
            series: series.map_or_else(String::new, |series| series.name.clone()),
            data_center: series.is_some_and(|series| series.group == DATA_CENTER),
        }
    };
    cards.into_iter().map(product).collect()
}

fn parse_list(xml: &str) -> Result<Vec<Entry>> {
    let mut reader = Reader::from_str(xml);
    let mut element = String::new();
    let mut name = String::new();
    let mut group = String::new();
    let mut entries = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(start) => {
                element = start.name().as_ref().to_owned();
                if let Some(parent) = attribute(&start, "ParentID")? {
                    group = parent;
                }
            }
            Event::Text(text) => match element.as_str() {
                "Name" => name = text.trim().to_owned(),
                "Value" => entries.push(Entry {
                    id: text.trim().to_owned(),
                    name: std::mem::take(&mut name),
                    group: std::mem::take(&mut group),
                }),
                _ => {}
            },
            Event::End(_) => element.clear(),
            Event::Eof => return Ok(entries),
            _ => {}
        }
    }
}

fn parse_drivers(body: &str) -> Result<Vec<Driver>> {
    #[derive(Deserialize)]
    struct Entry {
        #[serde(rename = "downloadInfo")]
        info: Driver,
    }
    let response: LookupResponse =
        serde_json::from_str(body).context("NVIDIA changed the response format")?;
    if response.success == "0" {
        bail!("NVIDIA offers no drivers for that combination");
    }
    let drivers = response
        .entries
        .into_iter()
        .map(|entry| Ok(serde_json::from_value::<Entry>(entry)?.info))
        .collect::<Result<Vec<_>>>()
        .context("NVIDIA changed the response format")?;
    ensure!(!drivers.is_empty(), "NVIDIA returned no drivers");
    Ok(drivers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRODUCTS: &str = "<LookupValueSearch><LookupValues>\
        <LookupValue ParentID=\"1\"><Name>NVIDIA GeForce RTX 4070 SUPER</Name><Value>1039</Value></LookupValue>\
        <LookupValue ParentID=\"1\"><Name>GeForce RTX 4070</Name><Value>1015</Value></LookupValue>\
        <LookupValue ParentID=\"1\"><Name>T600</Name><Value>946</Value></LookupValue>\
        <LookupValue ParentID=\"2\"><Name>T600</Name><Value>952</Value></LookupValue>\
        </LookupValues></LookupValueSearch>";

    fn ids(products: Vec<Product>) -> Vec<String> {
        products.into_iter().map(|product| product.id).collect()
    }

    /// A card of each series, with its ID.
    fn cards(groups: &[&str]) -> Vec<Product> {
        let series = "<LookupValues>\
            <LookupValue ParentID=\"1\"><Name>GeForce 10 Series</Name><Value>101</Value></LookupValue>\
            <LookupValue ParentID=\"1\"><Name>GeForce 10 Series (Notebooks)</Name><Value>102</Value></LookupValue>\
            <LookupValue ParentID=\"7\"><Name>RTX-Series</Name><Value>119</Value></LookupValue>\
            <LookupValue ParentID=\"3\"><Name>NVIDIA RTX Series</Name><Value>122</Value></LookupValue>\
            </LookupValues>";
        let card = |group: &&str| Entry {
            id: (*group).into(),
            name: "Card".into(),
            group: (*group).into(),
        };
        with_series(
            groups.iter().map(card).collect(),
            &parse_list(series).unwrap(),
        )
    }

    #[test]
    fn the_series_says_which_repeated_card_is_of_a_laptop() {
        let cards = cards(&["101", "102", "999"]);
        let shown: Vec<_> = cards
            .iter()
            .map(|card| (card.series.as_str(), card.is_laptop()))
            .collect();
        assert_eq!(
            shown,
            [
                ("GeForce 10 Series", false),
                ("GeForce 10 Series (Notebooks)", true),
                ("", false)
            ]
        );
    }

    #[test]
    fn chooses_the_repeated_card_of_this_computer() {
        let choose = |groups: [&str; 2], portable| ids(for_computer(cards(&groups), portable));
        assert_eq!(choose(["101", "102"], false), ["101"]);
        assert_eq!(choose(["101", "102"], true), ["102"]);
        assert_eq!(choose(["119", "122"], false), ["122"]);
        assert_eq!(choose(["119", "122"], true), ["119", "122"]);
    }

    #[test]
    fn matches_products_by_full_name_ignoring_the_brand() {
        let products = with_series(parse_list(PRODUCTS).unwrap(), &[]);
        let find = |name: &str| ids(find_products(products.clone(), name));
        assert_eq!(find("geforce rtx 4070 super"), ["1039"]);
        assert_eq!(find("NVIDIA GeForce RTX 4070"), ["1015"]);
        assert_eq!(find("T600"), ["946", "952"]);
        assert!(find("RTX").is_empty());
    }

    #[test]
    fn parses_success_and_reports_failure() {
        let ok = r#"{"Success":"3","IDS":[{"downloadInfo":{"Version":"621.47","DownloadURL":"u","ReleaseDateTime":"d"}}]}"#;
        assert_eq!(parse_drivers(ok).unwrap()[0].version, "621.47");
        let failed = r#"{"Success":"0","IDS":[{"downloadInfo":{"Success":"0","ID":""}}]}"#;
        assert!(parse_drivers(failed).is_err());
    }

    #[test]
    fn a_damaged_download_is_not_used_again() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("driver.exe");
        fs::write(&file, "damaged").unwrap();
        assert!(!is_complete(&file, 7));
    }

    #[test]
    fn accepts_only_https_nvidia_downloads() {
        let name = trusted_file_name("https://us.download.nvidia.com/Windows/1/a-1.exe").unwrap();
        assert_eq!(name, "a-1.exe");
        for url in [
            "http://us.download.nvidia.com/a.exe",
            "https://nvidia.com.example.org/a.exe",
            "https://evilnvidia.com/a.exe",
            "https://us.download.nvidia.com/a.zip",
            "https://us.download.nvidia.com/a%5C..%5Cb.exe",
        ] {
            assert!(trusted_file_name(url).is_err(), "{url}");
        }
    }
}
