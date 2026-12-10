//! `settings.search`: Settings > Privacy & security > Search permissions.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag};
use crate::resource::Effect;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Search {
    /// Show web (Bing) results and suggestions when searching from Start or
    /// the taskbar. Turning this off also sets the per-user policy
    /// `DisableSearchBoxSuggestions`, which also turns off recent search
    /// suggestions in the File Explorer search box. Users can't write their
    /// own policies, so this needs admin.
    pub show_web_results: Option<bool>,
    /// Show search highlights (trending searches and daily content) in Search.
    pub show_search_highlights: Option<bool>,
    /// Cloud content search: include results from your Microsoft account
    /// (OneDrive, Outlook, Bing).
    pub cloud_content_microsoft_account: Option<bool>,
    /// Cloud content search: include results from your work or school
    /// account (OneDrive for Business, Outlook, SharePoint).
    pub cloud_content_work_account: Option<bool>,
    /// Search history on this device: use your searches to improve results.
    pub enable_search_history: Option<bool>,
    /// SafeSearch filtering of adult content in web results.
    pub safe_search: Option<SafeSearch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SafeSearch {
    Off,
    Moderate,
    Strict,
}

const NOTE: Effect =
    Effect::Note("Search settings take effect the next time Search opens; sign out if they don't");

pub fn resources(search: &Search, out: &mut Resources) -> Result<()> {
    const SEARCH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Search";
    const SETTINGS: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\SearchSettings";
    const POLICY: &str = r"HKCU\Software\Policies\Microsoft\Windows\Explorer";
    let note = [NOTE];

    if let Some(on) = search.show_web_results {
        dword(out, SEARCH, "BingSearchEnabled", flag(on), &note)?;
        let policy = [Effect::SettingChange("Policy"), Effect::RestartExplorer];
        dword(
            out,
            POLICY,
            "DisableSearchBoxSuggestions",
            flag(!on),
            &policy,
        )?;
    }
    let flags = [
        (search.show_search_highlights, "IsDynamicSearchBoxEnabled"),
        (
            search.cloud_content_microsoft_account,
            "IsMSACloudSearchEnabled",
        ),
        (search.cloud_content_work_account, "IsAADCloudSearchEnabled"),
        (search.enable_search_history, "IsDeviceSearchHistoryEnabled"),
    ];
    for (option, name) in flags {
        if let Some(on) = option {
            dword(out, SETTINGS, name, flag(on), &note)?;
        }
    }
    if let Some(level) = search.safe_search {
        let value = match level {
            SafeSearch::Off => 0,
            SafeSearch::Moderate => 1,
            SafeSearch::Strict => 2,
        };
        dword(out, SETTINGS, "SafeSearchMode", value, &note)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn parses_search() {
        let config = Config::parse(
            "settings:
  search:
    showWebResults: false
    showSearchHighlights: false
    cloudContentMicrosoftAccount: false
    cloudContentWorkAccount: true
    enableSearchHistory: false
    safeSearch: strict
",
        )
        .unwrap();
        let search = config.settings.search.unwrap();
        assert_eq!(search.safe_search, Some(SafeSearch::Strict));
        assert_eq!(search.cloud_content_work_account, Some(true));
        let mut out = Vec::new();
        resources(&search, &mut out).unwrap();
        assert_eq!(out.len(), 7);

        assert!(Config::parse("settings:\n  search:\n    safeSearch: high\n").is_err());
    }
}
