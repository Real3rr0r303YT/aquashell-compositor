// AquaShell Compositor - a macOS-inspired shell layer for Windows 10 and 11.
// Copyright (C) 2026 Real3rr0r303YT
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! UI language: English (the source strings) and German.
//!
//! UI code keeps writing English literals; `tr` maps them to the language
//! set in `[general] language`. Unknown strings are returned unchanged, so a
//! missing translation never hides a label.

use crate::config;

/// Languages the UI can show: (config value, native name).
pub const LANGUAGES: &[(&str, &str)] = &[("en", "English"), ("de", "Deutsch")];

/// True when the UI should be German.
pub fn is_german() -> bool {
    config::current().general.language == "de"
}

/// Translates an English UI string into the configured language.
pub fn tr(s: &str) -> String {
    translate(&config::current().general.language, s)
}

/// Picks the English or German text directly (for longer sentences).
pub fn pick(en: &'static str, de: &'static str) -> &'static str {
    if is_german() {
        de
    } else {
        en
    }
}

/// Pure translation used by `tr` (and tests).
pub fn translate(lang: &str, s: &str) -> String {
    if lang != "de" {
        return s.to_string();
    }
    if let Some(t) = german(s) {
        return t.to_string();
    }
    // Patterns with an embedded name or number.
    let patterns: [(&str, &str, &str, &str); 6] = [
        ("Quit ", "", "", " beenden"),
        ("Hide ", "", "", " ausblenden"),
        ("About ", "", "Über ", ""),
        ("Open ", "", "", " öffnen"),
        ("Battery ", "", "Batterie ", ""),
        ("Could not open ", "", "", " konnte nicht geöffnet werden"),
    ];
    for (prefix, suffix, de_prefix, de_suffix) in patterns {
        if let Some(rest) = s.strip_prefix(prefix).and_then(|r| r.strip_suffix(suffix)) {
            if !rest.is_empty() {
                return format!("{de_prefix}{rest}{de_suffix}");
            }
        }
    }
    if let Some(n) = s.strip_suffix(" devices") {
        if n.chars().all(|c| c.is_ascii_digit()) {
            return format!("{n} Geräte");
        }
    }
    if let Some(rest) = s
        .strip_prefix("Joining \u{201c}")
        .and_then(|r| r.strip_suffix("\u{201d}\u{2026}"))
    {
        return format!("Verbinde mit \u{201e}{rest}\u{201c}\u{2026}");
    }
    s.to_string()
}

fn german(s: &str) -> Option<&'static str> {
    Some(match s {
        // AquaShell menu
        "About AquaShell" => "Über AquaShell",
        "Settings\u{2026}" => "Einstellungen\u{2026}",
        "Edit Config" => "Konfiguration bearbeiten",
        "Reload Config" => "Konfiguration neu laden",
        "Applications Finder" => "Programme",
        "Choose Wallpaper Image\u{2026}" => "Hintergrundbild wählen\u{2026}",
        "Choose Wallpaper Engine Scene\u{2026}" => "Wallpaper-Engine-Szene wählen\u{2026}",
        "Show Dock" => "Dock anzeigen",
        "Replace Start Menu" => "Startmenü ersetzen",
        "Open Log File" => "Protokolldatei öffnen",
        "Setup Wizard\u{2026}" => "Einrichtungsassistent\u{2026}",
        "Restore Windows Explorer" => "Windows Explorer wiederherstellen",
        "Sleep" => "Ruhezustand",
        "Lock Screen" => "Bildschirm sperren",
        "Restart Shell" => "Shell neu starten",
        "AquaShell Settings\u{2026}" => "AquaShell-Einstellungen\u{2026}",
        "Edit Config File" => "Konfigurationsdatei bearbeiten",
        "Restart AquaShell" => "AquaShell neu starten",
        "Restart\u{2026}" => "Neustarten\u{2026}",
        "Shut Down\u{2026}" => "Ausschalten\u{2026}",
        "Log Out\u{2026}" => "Abmelden\u{2026}",
        "Support on Buy Me a Coffee \u{2615}" => "Auf Buy Me a Coffee unterstützen \u{2615}",
        "Quit AquaShell" => "AquaShell beenden",
        "Uninstall AquaShell\u{2026}" => "AquaShell deinstallieren\u{2026}",
        // Application menus
        "File" => "Datei",
        "Edit" => "Bearbeiten",
        "View" => "Darstellung",
        "Window" => "Fenster",
        "Help" => "Hilfe",
        "New" => "Neu",
        "New Window" => "Neues Fenster",
        "Open" => "Öffnen",
        "Open\u{2026}" => "Öffnen\u{2026}",
        "Save" => "Speichern",
        "Save As\u{2026}" => "Speichern unter\u{2026}",
        "Print\u{2026}" => "Drucken\u{2026}",
        "Close Window" => "Fenster schließen",
        "Undo" => "Widerrufen",
        "Redo" => "Wiederholen",
        "Cut" => "Ausschneiden",
        "Copy" => "Kopieren",
        "Paste" => "Einsetzen",
        "Select All" => "Alles auswählen",
        "Find\u{2026}" => "Suchen\u{2026}",
        "Zoom In" => "Vergrößern",
        "Zoom Out" => "Verkleinern",
        "Actual Size" => "Originalgröße",
        "Enter Full Screen" => "Vollbildmodus",
        "Minimize" => "Minimieren",
        "Zoom" => "Zoomen",
        "Center" => "Zentrieren",
        "Restore" => "Wiederherstellen",
        "Move Window to Left" => "Fenster nach links bewegen",
        "Move Window to Right" => "Fenster nach rechts bewegen",
        "Hide Others" => "Andere ausblenden",
        "Quit" => "Beenden",
        "AquaShell Help" => "AquaShell-Hilfe",
        "Could not focus the application" => "Das Programm konnte nicht aktiviert werden",
        // Status menus
        "Wi-Fi" => "WLAN",
        "Wi-Fi Settings\u{2026}" => "WLAN-Einstellungen\u{2026}",
        "No Wi-Fi adapter" => "Kein WLAN-Adapter",
        "Current Network" => "Aktuelles Netzwerk",
        "Known Network" => "Bekanntes Netzwerk",
        "Known Networks" => "Bekannte Netzwerke",
        "Other Networks" => "Andere Netzwerke",
        "No other networks" => "Keine weiteren Netzwerke",
        "Looking for networks\u{2026}" => "Suche nach Netzwerken\u{2026}",
        "Other networks are hidden by Windows" => {
            "Andere Netzwerke werden von Windows ausgeblendet"
        }
        "Turn On Location Services\u{2026}" => "Ortungsdienste aktivieren\u{2026}",
        "Bluetooth Settings\u{2026}" => "Bluetooth-Einstellungen\u{2026}",
        "Devices" => "Geräte",
        "No paired devices" => "Keine gekoppelten Geräte",
        "Sound" => "Ton",
        "Sound Settings\u{2026}" => "Ton-Einstellungen\u{2026}",
        "Mute" => "Stumm",
        "No output device" => "Kein Ausgabegerät",
        "Battery Settings\u{2026}" => "Batterie-Einstellungen\u{2026}",
        "No battery" => "Keine Batterie",
        "Power Source: Battery" => "Stromquelle: Batterie",
        "Power Source: Power Adapter" => "Stromquelle: Netzteil",
        "Date & Time Settings\u{2026}" => "Datum & Uhrzeit\u{2026}",
        "Settings" => "Einstellungen",
        "Connected" => "Verbunden",
        // Control Center
        "Control Center" => "Kontrollzentrum",
        "Appearance" => "Erscheinungsbild",
        "Auto" => "Automatisch",
        "Light" => "Hell",
        "Dark" => "Dunkel",
        "Clear" => "Klar",
        "Glass Blur" => "Glasunschärfe",
        "Game Mode" => "Spielmodus",
        "Automatic for fullscreen games" => "Automatisch bei Vollbildspielen",
        "Display" => "Display",
        "Wallpaper" => "Hintergrundbild",
        "Choose Image\u{2026}" => "Bild wählen\u{2026}",
        "Not connected" => "Nicht verbunden",
        "Not available" => "Nicht verfügbar",
        "Not supported" => "Nicht unterstützt",
        "Checking\u{2026}" => "Wird geprüft\u{2026}",
        "On" => "Ein",
        "Off" => "Aus",
        // Dock and Finder
        "Keep in Dock" => "Im Dock behalten",
        "Remove from Dock" => "Aus dem Dock entfernen",
        "Show in Explorer" => "Im Explorer zeigen",
        "Recycle Bin" => "Papierkorb",
        "Empty Recycle Bin" => "Papierkorb entleeren",
        "Search" => "Suchen",
        "No results" => "Keine Treffer",
        "Loading applications\u{2026}" => "Programme werden geladen\u{2026}",
        // About
        "Close" => "Schließen",
        "Source Code" => "Quellcode",
        "Version" => "Version",
        "1 device" => "1 Gerät",
        "Configuration reloaded" => "Konfiguration neu geladen",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_identity() {
        assert_eq!(translate("en", "Quit AquaShell"), "Quit AquaShell");
        assert_eq!(translate("en", "Wi-Fi"), "Wi-Fi");
    }

    #[test]
    fn german_table_and_patterns() {
        assert_eq!(translate("de", "Quit AquaShell"), "AquaShell beenden");
        assert_eq!(translate("de", "Quit Notepad"), "Notepad beenden");
        assert_eq!(translate("de", "Hide Code"), "Code ausblenden");
        assert_eq!(translate("de", "Battery 80%"), "Batterie 80%");
        assert_eq!(
            translate("de", "Joining \u{201c}Home\u{201d}\u{2026}"),
            "Verbinde mit \u{201e}Home\u{201c}\u{2026}"
        );
        // Unknown text (app names, SSIDs) stays as it is.
        assert_eq!(translate("de", "Visual Studio Code"), "Visual Studio Code");
    }
}
