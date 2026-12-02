//! Which fonts the terminal draws with: the command line first, then the
//! saved preferences, then the platform's own monospace font. A list of
//! families is tried in order, and the first one that can draw the grid is
//! used.

/// The fonts asked for, before any is checked.
#[derive(Clone, Debug, PartialEq)]
pub struct FontRequest {
    /// Families to try in order, ending with the platform's own.
    pub families: Vec<String>,
    pub size: f32,
    /// Fonts tried in order for characters the family lacks.
    pub fallbacks: Vec<String>,
}

/// The terminal's fonts once one family is picked.
#[derive(Clone, Debug, PartialEq)]
pub struct FontChoice {
    pub family: String,
    pub size: f32,
    pub fallbacks: Vec<String>,
}

/// Fonts given on the command line, which win over the saved ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontOverrides {
    /// Comma-separated families, as `--font` takes them.
    pub family: Option<String>,
    pub size: Option<f32>,
}

pub const DEFAULT_SIZE: f32 = 14.0;
const MIN_SIZE: f32 = 6.0;
const MAX_SIZE: f32 = 72.0;

/// Japanese fonts tried after the user's own, so a machine without them
/// still finds one that ships with it.
const BUILT_IN_FALLBACKS: [&str; 4] =
    ["Noto Sans CJK JP", "IPAGothic", "Yu Gothic UI", "MS Gothic"];

pub fn default_family() -> &'static str {
    if cfg!(windows) {
        "Cascadia Mono"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "DejaVu Sans Mono"
    }
}

fn named(name: &str) -> Option<&str> {
    Some(name.trim()).filter(|name| !name.is_empty())
}

/// Adds `name` unless it is listed already, whatever its case.
fn push_new(names: &mut Vec<String>, name: &str) {
    if !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
        names.push(name.to_owned());
    }
}

pub fn choose(overrides: &FontOverrides, settings: &crate::settings::Settings) -> FontRequest {
    let given = overrides
        .family
        .as_deref()
        .map(parse_list)
        .filter(|families| !families.is_empty())
        .unwrap_or_else(|| settings.font_families.clone());
    let mut families = Vec::new();
    for name in given.iter().map(String::as_str).chain([default_family()]) {
        push_new(&mut families, name);
    }
    let size = overrides
        .size
        .or(settings.font_size)
        .filter(|size| size.is_finite())
        .map_or(DEFAULT_SIZE, |size| size.clamp(MIN_SIZE, MAX_SIZE));
    let mut fallbacks = Vec::new();
    let user = settings.fallback_fonts.iter().map(String::as_str);
    for name in user.chain(BUILT_IN_FALLBACKS).filter_map(named) {
        push_new(&mut fallbacks, name);
    }
    FontRequest {
        families,
        size,
        fallbacks,
    }
}

/// The first of `request`'s families that `verdict` passes, under the
/// name `verdict` gives it, and what was wrong with each one passed over.
/// When none passes, the first of `spares` that does is used: a failed
/// family must not draw the grid, since the platform would swap in a
/// proportional one. Only when no spare passes either is the platform's
/// own name used, as nothing better is left.
pub fn pick(
    request: FontRequest,
    spares: &[String],
    mut verdict: impl FnMut(&str) -> Result<String, FontProblem>,
) -> (FontChoice, Option<String>) {
    let mut skipped = Vec::new();
    let mut family = None;
    for name in &request.families {
        match verdict(name) {
            Ok(found) => {
                family = Some(found);
                break;
            }
            // Why the platform's own is not named: it is used all the same.
            Err(_) if name == default_family() => {}
            Err(problem) => skipped.push(problem.describe(name)),
        }
    }
    let family = family
        .or_else(|| spares.iter().find_map(|name| verdict(name).ok()))
        .unwrap_or_else(|| default_family().to_owned());
    let message = (!skipped.is_empty()).then(|| format!("{}; using {family}", skipped.join("; ")));
    let choice = FontChoice {
        family,
        size: request.size,
        fallbacks: request.fallbacks,
    };
    (choice, message)
}

/// A comma-separated list of font names as the settings field shows it.
pub fn parse_list(text: &str) -> Vec<String> {
    text.split(',')
        .filter_map(named)
        .map(str::to_owned)
        .collect()
}

pub fn format_list(names: &[String]) -> String {
    names.join(", ")
}

/// The size field's text for `size`, as the terminal uses it.
pub fn size_text(size: Option<f32>) -> String {
    size.map(|size| size.to_string()).unwrap_or_default()
}

/// Lowercase letters and digits only, so "DejaVuSansMono" meets
/// "DejaVu Sans Mono".
fn squeeze(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Installed families for the name being typed, the last one in `text`:
/// those starting with it first, then those containing it. Names listed
/// earlier in `text`, and a name typed in full, are left out. `keep` is
/// asked only about names that would show, until `limit` are kept.
pub fn suggest(
    text: &str,
    installed: &[String],
    limit: usize,
    mut keep: impl FnMut(&str) -> bool,
) -> Vec<String> {
    let typed = text.rsplit(',').next().unwrap_or(text).trim();
    let query = squeeze(typed);
    if query.is_empty()
        || installed
            .iter()
            .any(|name| name.eq_ignore_ascii_case(typed))
    {
        return Vec::new();
    }
    let listed = parse_list(text);
    let earlier = &listed[..listed.len().saturating_sub(1)];
    let fresh = |name: &&String| !earlier.iter().any(|known| known.eq_ignore_ascii_case(name));
    let starts = installed
        .iter()
        .filter(|name| squeeze(name).starts_with(&query));
    let contains = installed.iter().filter(|name| {
        let squeezed = squeeze(name);
        !squeezed.starts_with(&query) && squeezed.contains(&query)
    });
    starts
        .chain(contains)
        .filter(fresh)
        .filter(|name| keep(name))
        .take(limit)
        .cloned()
        .collect()
}

/// `text` with the name being typed replaced by `name`.
pub fn complete(text: &str, name: &str) -> String {
    let mut names = parse_list(text);
    if !text.trim_end().ends_with(',') {
        names.pop();
    }
    names.push(name.to_owned());
    format_list(&names)
}

/// The settings' fields that take fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Families,
    Size,
    Fallbacks,
}

/// The settings' font fields as typed: blank is the default, a size that
/// is not a number keeps the saved one.
pub struct FontFields<'a> {
    pub families: &'a str,
    pub size: &'a str,
    pub fallbacks: &'a str,
    /// The field `Enter` was pressed in, which stops overriding from the
    /// command line even when its saved value stays the same.
    pub entered: Option<Field>,
}

/// Writes `fields` into `settings` and reports whether anything changed. A
/// field that changed stops overriding from the command line, so what was
/// just typed shows.
pub fn apply_fields(
    fields: &FontFields<'_>,
    settings: &mut crate::settings::Settings,
    overrides: &mut FontOverrides,
) -> bool {
    let families = parse_list(fields.families);
    let size = match fields.size.trim() {
        "" => None,
        text => match text.parse::<f32>() {
            Ok(size) if size.is_finite() => Some(size.clamp(MIN_SIZE, MAX_SIZE)),
            _ => settings.font_size,
        },
    };
    let fallbacks = parse_list(fields.fallbacks);
    let mut changed = false;
    let entered = |field| fields.entered == Some(field);
    if settings.font_families != families || entered(Field::Families) && overrides.family.is_some()
    {
        settings.font_families = families;
        overrides.family = None;
        changed = true;
    }
    if settings.font_size != size || entered(Field::Size) && overrides.size.is_some() {
        settings.font_size = size;
        overrides.size = None;
        changed = true;
    }
    if settings.fallback_fonts != fallbacks {
        settings.fallback_fonts = fallbacks;
        changed = true;
    }
    changed
}

/// Why a family cannot draw the terminal's grid.
#[derive(Clone, Debug, PartialEq)]
pub enum FontProblem {
    /// Not installed; `similar` are installed names sharing its first word.
    Missing { similar: Vec<String> },
    /// Its letters differ in width, so text drifts off the cells.
    Proportional,
    /// It has no letters to measure a cell by, as with a symbol font.
    Unmeasurable,
}

impl FontProblem {
    pub fn describe(&self, family: &str) -> String {
        match self {
            Self::Missing { similar } if similar.is_empty() => {
                format!("font \"{family}\" is not installed")
            }
            Self::Missing { similar } => format!(
                "font \"{family}\" is not installed (try {})",
                similar.join(", ")
            ),
            Self::Proportional => format!("font \"{family}\" is not monospaced"),
            Self::Unmeasurable => format!("font \"{family}\" has no letters to measure"),
        }
    }
}

/// Whether `advances`, the widths of `i` and `M`, are those of a monospaced
/// font.
pub fn monospaced(advances: (f32, f32)) -> bool {
    let (narrow, wide) = advances;
    (narrow - wide).abs() <= wide * 0.02
}

/// The installed family `name` names, spelled as the platform lists it.
/// Why the platform's spelling: Linux finds a family only by its exact
/// name, so "dejavu sans mono" would load another font.
pub fn installed_name<'a>(name: &str, installed: &'a [String]) -> Option<&'a String> {
    installed
        .iter()
        .find(|known| known.eq_ignore_ascii_case(name.trim()))
}

/// `names` spelled as the platform lists them where it has them.
pub fn installed_names(names: &[String], installed: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|name| installed_name(name, installed).unwrap_or(name).clone())
        .collect()
}

/// The platform's name for `family` if it can draw the grid. `installed`
/// are the platform's family names; `advances` measures `i` and `M` in a
/// family found there.
pub fn check(
    family: &str,
    installed: &[String],
    advances: impl FnOnce(&str) -> Option<(f32, f32)>,
) -> Result<String, FontProblem> {
    let Some(found) = installed_name(family, installed) else {
        // Why the part before a hyphen, compared without spaces: a typed
        // "HackGen-Regular" or "DejaVuSansMono-Bold" is a face's name, and
        // the platform lists the families "HackGen" and "DejaVu Sans Mono".
        let stem = squeeze(family.split(['-', '_']).next().unwrap_or(family));
        let similar = installed
            .iter()
            .filter(|name| !stem.is_empty() && squeeze(name).starts_with(&stem))
            .take(4)
            .cloned()
            .collect();
        return Err(FontProblem::Missing { similar });
    };
    match advances(found) {
        None => Err(FontProblem::Unmeasurable),
        Some(advances) if !monospaced(advances) => Err(FontProblem::Proportional),
        Some(_) => Ok(found.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    fn installed() -> Vec<String> {
        names(&[
            "Cascadia Mono",
            "Consolas",
            "HackGen",
            "HackGen Console NF",
            "Myrica M",
            "Segoe UI",
        ])
    }

    #[test]
    fn without_any_choice_the_platform_font_and_the_built_in_japanese_fonts_are_used() {
        let request = choose(&FontOverrides::default(), &Settings::default());
        assert_eq!(request.families, [default_family()]);
        assert_eq!(request.size, DEFAULT_SIZE);
        assert_eq!(request.fallbacks, BUILT_IN_FALLBACKS.map(String::from));
    }

    #[test]
    fn saved_families_come_before_the_platform_font_and_the_command_line_wins_over_them() {
        let settings = Settings {
            font_families: names(&["HackGen Console NF", "Consolas"]),
            font_size: Some(16.0),
            ..Settings::default()
        };
        let saved = choose(&FontOverrides::default(), &settings);
        assert_eq!(
            saved.families,
            ["HackGen Console NF", "Consolas", default_family()]
        );
        assert_eq!(saved.size, 16.0);
        let given = FontOverrides {
            family: Some("Myrica M, Consolas".into()),
            size: Some(12.0),
        };
        let chosen = choose(&given, &settings);
        assert_eq!(chosen.families, ["Myrica M", "Consolas", default_family()]);
        assert_eq!(chosen.size, 12.0);
    }

    #[test]
    fn the_users_fallback_fonts_come_before_the_built_in_ones_without_repeats() {
        let settings = Settings {
            fallback_fonts: names(&["BIZ UDGothic", " ", "ms gothic"]),
            ..Settings::default()
        };
        let request = choose(&FontOverrides::default(), &settings);
        assert_eq!(
            request.fallbacks,
            [
                "BIZ UDGothic",
                "ms gothic",
                "Noto Sans CJK JP",
                "IPAGothic",
                "Yu Gothic UI"
            ]
        );
    }

    #[test]
    fn an_unusable_size_falls_back_to_the_default_and_a_tiny_one_to_the_least() {
        let settings = Settings {
            font_size: Some(f32::NAN),
            ..Settings::default()
        };
        assert_eq!(
            choose(&FontOverrides::default(), &settings).size,
            DEFAULT_SIZE
        );
        let tiny = Settings {
            font_size: Some(1.0),
            ..Settings::default()
        };
        assert_eq!(choose(&FontOverrides::default(), &tiny).size, MIN_SIZE);
    }

    #[test]
    fn the_first_family_that_can_draw_the_grid_is_used_and_the_ones_passed_over_are_named() {
        let request = FontRequest {
            families: names(&["HackGen-Regular", "Segoe UI", "Consolas", default_family()]),
            size: 14.0,
            fallbacks: Vec::new(),
        };
        let widths = |name: &str| match name {
            "Segoe UI" => Some((3.0, 11.0)),
            _ => Some((7.0, 7.0)),
        };
        let (choice, message) = pick(request, &[], |name| check(name, &installed(), widths));
        assert_eq!(choice.family, "Consolas");
        assert_eq!(
            message.as_deref(),
            Some("font \"HackGen-Regular\" is not installed (try HackGen, HackGen Console NF); font \"Segoe UI\" is not monospaced; using Consolas")
        );
    }

    #[test]
    fn the_platform_font_is_used_when_nothing_before_it_can_be() {
        let request = FontRequest {
            families: names(&["Nope", default_family()]),
            size: 14.0,
            fallbacks: Vec::new(),
        };
        let (choice, message) = pick(request, &[], |name| check(name, &[], |_| None));
        assert_eq!(choice.family, default_family());
        assert_eq!(
            message,
            Some(format!(
                "font \"Nope\" is not installed; using {}",
                default_family()
            ))
        );
    }

    #[test]
    fn a_failing_last_family_is_not_used_when_the_platform_font_is_missing() {
        // Without the platform's font installed, choose leaves a user's
        // family last.
        let request = FontRequest {
            families: names(&[default_family(), "Segoe UI"]),
            size: 14.0,
            fallbacks: Vec::new(),
        };
        let (choice, _) = pick(request, &[], |name| {
            check(name, &installed(), |_| Some((3.0, 11.0)))
        });
        assert_eq!(choice.family, default_family());
    }

    #[test]
    fn when_no_family_asked_for_can_be_used_an_installed_monospaced_one_is() {
        // Neither the user's family nor the platform's own is installed.
        let request = FontRequest {
            families: names(&["Nope", default_family()]),
            size: 14.0,
            fallbacks: Vec::new(),
        };
        let widths = |name: &str| match name {
            "Consolas" => Some((7.0, 7.0)),
            _ => Some((3.0, 11.0)),
        };
        let (choice, message) = pick(request, &names(&["Segoe UI", "Consolas"]), |name| {
            check(name, &installed(), widths)
        });
        assert_eq!(choice.family, "Consolas");
        assert_eq!(
            message.as_deref(),
            Some("font \"Nope\" is not installed; using Consolas")
        );
    }

    #[test]
    fn a_family_without_letters_to_measure_is_passed_over() {
        let request = FontRequest {
            families: names(&["Myrica M", "Consolas"]),
            size: 14.0,
            fallbacks: Vec::new(),
        };
        let measure = |name: &str| (name == "Consolas").then_some((7.0, 7.0));
        let (choice, message) = pick(request, &[], |name| check(name, &installed(), measure));
        assert_eq!(choice.family, "Consolas");
        assert_eq!(
            message.as_deref(),
            Some("font \"Myrica M\" has no letters to measure; using Consolas")
        );
    }

    #[test]
    fn a_family_typed_in_another_case_is_used_as_the_platform_spells_it() {
        let mut measured = None;
        let found = check("hackgen console nf", &installed(), |name| {
            measured = Some(name.to_owned());
            Some((7.0, 7.0))
        });
        assert_eq!(found.as_deref(), Ok("HackGen Console NF"));
        assert_eq!(
            measured.as_deref(),
            Some("HackGen Console NF"),
            "measured by that name too"
        );
        assert_eq!(
            installed_names(&names(&["consolas", "BIZ UDGothic"]), &installed()),
            ["Consolas", "BIZ UDGothic"],
            "fallbacks too, and a name not found stays as typed"
        );
    }

    #[test]
    fn suggestions_match_the_name_being_typed_starting_ones_first() {
        let shown = suggest("Consolas, hack", &installed(), 8, |_| true);
        assert_eq!(shown, ["HackGen", "HackGen Console NF"]);
        let inside = suggest("mono", &installed(), 8, |_| true);
        assert_eq!(inside, ["Cascadia Mono"], "a name containing it shows too");
        let squeezed = suggest("hackgenconsole", &installed(), 8, |_| true);
        assert_eq!(squeezed, ["HackGen Console NF"], "spaces need not be typed");
    }

    #[test]
    fn no_suggestions_show_for_an_empty_or_complete_name_or_one_listed_already() {
        assert!(suggest("Consolas, ", &installed(), 8, |_| true).is_empty());
        assert!(suggest("HackGen", &installed(), 8, |_| true).is_empty());
        assert_eq!(
            suggest("HackGen Console NF, hack", &installed(), 8, |_| true),
            ["HackGen"]
        );
    }

    #[test]
    fn suggestions_keep_only_what_keep_passes_and_stop_at_the_limit() {
        let mut asked = Vec::new();
        let shown = suggest("a", &installed(), 1, |name| {
            asked.push(name.to_owned());
            name != "Cascadia Mono"
        });
        assert_eq!(shown, ["Consolas"]);
        assert_eq!(
            asked,
            ["Cascadia Mono", "Consolas"],
            "no more is asked after the limit"
        );
    }

    #[test]
    fn choosing_a_suggestion_replaces_the_name_being_typed() {
        assert_eq!(complete("Consolas, hack", "HackGen"), "Consolas, HackGen");
        assert_eq!(complete("hack", "HackGen"), "HackGen");
        assert_eq!(complete("Consolas, ", "HackGen"), "Consolas, HackGen");
    }

    #[test]
    fn the_fallback_field_reads_and_writes_a_comma_separated_list() {
        assert_eq!(
            parse_list(" BIZ UDGothic , ,MS Gothic"),
            ["BIZ UDGothic", "MS Gothic"]
        );
        assert_eq!(
            format_list(&names(&["BIZ UDGothic", "MS Gothic"])),
            "BIZ UDGothic, MS Gothic"
        );
    }

    #[test]
    fn typed_fields_are_saved_and_stop_the_command_line_from_overriding_them() {
        let mut settings = Settings::default();
        let mut overrides = FontOverrides {
            family: Some("Consolas".into()),
            size: Some(12.0),
        };
        let fields = FontFields {
            families: " HackGen Console NF , Consolas",
            size: "",
            fallbacks: "BIZ UDGothic",
            entered: None,
        };
        assert!(apply_fields(&fields, &mut settings, &mut overrides));
        assert_eq!(settings.font_families, ["HackGen Console NF", "Consolas"]);
        assert_eq!(settings.fallback_fonts, ["BIZ UDGothic"]);
        assert_eq!(overrides.family, None, "the typed families show");
        assert_eq!(
            overrides.size,
            Some(12.0),
            "an untouched size keeps the command line's"
        );
        assert!(
            !apply_fields(&fields, &mut settings, &mut overrides),
            "nothing new"
        );
    }

    #[test]
    fn a_size_that_is_not_a_number_keeps_the_saved_one_and_a_blank_one_clears_it() {
        let mut settings = Settings {
            font_size: Some(16.0),
            ..Settings::default()
        };
        let mut overrides = FontOverrides::default();
        let mut fields = FontFields {
            families: "",
            size: "big",
            fallbacks: "",
            entered: None,
        };
        assert!(!apply_fields(&fields, &mut settings, &mut overrides));
        assert_eq!(settings.font_size, Some(16.0));
        assert_eq!(
            size_text(settings.font_size),
            "16",
            "the field shows what is kept"
        );
        fields.size = "100";
        assert!(apply_fields(&fields, &mut settings, &mut overrides));
        assert_eq!(settings.font_size, Some(MAX_SIZE));
        assert_eq!(size_text(settings.font_size), "72");
        fields.size = " ";
        assert!(apply_fields(&fields, &mut settings, &mut overrides));
        assert_eq!(settings.font_size, None);
    }

    #[test]
    fn entering_the_saved_value_again_stops_the_command_line_overriding_it() {
        let mut settings = Settings {
            font_size: Some(16.0),
            ..Settings::default()
        };
        let mut overrides = FontOverrides {
            family: None,
            size: Some(20.0),
        };
        let mut fields = FontFields {
            families: "",
            size: "16",
            fallbacks: "",
            entered: None,
        };
        assert!(
            !apply_fields(&fields, &mut settings, &mut overrides),
            "a mere blur"
        );
        assert_eq!(overrides.size, Some(20.0));
        fields.entered = Some(Field::Size);
        assert!(apply_fields(&fields, &mut settings, &mut overrides));
        assert_eq!(overrides.size, None, "16 is what was entered");
        assert!(
            !apply_fields(&fields, &mut settings, &mut overrides),
            "nothing new after"
        );
    }

    #[test]
    fn a_face_name_without_the_familys_spaces_still_finds_it() {
        let installed = names(&["DejaVu Sans", "DejaVu Sans Mono"]);
        assert_eq!(
            check("DejaVuSansMono-Regular", &installed, |_| None),
            Err(FontProblem::Missing {
                similar: names(&["DejaVu Sans Mono"])
            })
        );
    }
}
