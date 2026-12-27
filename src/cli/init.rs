// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `runebender init`: scaffold a new `.lilufo` package or font repository for a design standard.

use std::path::{Path, PathBuf};

use runebender::font::project::Project;
use runebender::font::standard::DesignStandard;
use serde_json::json;

use super::output::{CliError, CommandOutput, CommandResult, push_line};

/// Arguments of `init`.
#[derive(clap::Args)]
pub(in crate::cli) struct InitArgs {
    /// Target `.lilufo` / `.lilufo.json` path, or a new font repository directory.
    path: PathBuf,
    /// Design standard: `font-garden` (1024 UPM, 8/2 dyadic grid) or `google-fonts` (1000 UPM).
    #[arg(long, default_value = "font-garden")]
    standard: String,
    /// Family name for the new font (defaults to the target folder or package stem).
    #[arg(long)]
    family: Option<String>,
    /// Style name for the initial master.
    #[arg(long, default_value = "Regular")]
    style: String,
    /// Create a minimal font containing only `.notdef` and `space`.
    #[arg(long)]
    minimal: bool,
}

fn is_direct_lilufo_package(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".lilufo") || name.ends_with(".lilufo.json"))
}

fn strip_lilufo_suffix(file_name: &str) -> &str {
    file_name
        .strip_suffix(".lilufo.json")
        .or_else(|| file_name.strip_suffix(".lilufo"))
        .unwrap_or(file_name)
}

fn derive_family_name(path: &Path, explicit: Option<&str>) -> String {
    if let Some(name) = explicit.map(str::trim).filter(|name| !name.is_empty()) {
        return name.to_owned();
    }
    let raw = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(strip_lilufo_suffix)
        .unwrap_or_default()
        .trim();
    if raw.is_empty() {
        "Untitled".to_owned()
    } else {
        raw.to_owned()
    }
}

fn family_slug(family: &str) -> String {
    let slug: String = family
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        .collect();
    if slug.is_empty() {
        "Untitled".to_owned()
    } else {
        slug
    }
}

fn build_project(
    package_path: &Path,
    family: &str,
    style: &str,
    standard: DesignStandard,
    minimal: bool,
) -> Result<Project, CliError> {
    let mut project = Project::new_canonical_font_with_standard(
        package_path.to_path_buf(),
        family,
        style,
        400,
        standard,
    )
    .map_err(CliError::failed)?;
    if minimal {
        let prune: Vec<String> = project
            .glyph_names()
            .filter(|&name| name != ".notdef" && name != "space")
            .map(str::to_owned)
            .collect();
        for name in prune {
            project
                .remove_document_glyph(&name)
                .map_err(|error| CliError::failed(error.to_string()))?;
        }
    }
    Ok(project)
}

fn repository_readme(family: &str, slug: &str, standard: DesignStandard) -> String {
    let spec = standard.spec();
    let grid_desc = match (spec.grid.structure_step, spec.grid.optical_step) {
        (Some(structure), Some(optical)) => {
            format!(
                "dyadic `{structure} / {optical}` grid (`width_step = {}`)",
                spec.grid.width_step
            )
        }
        _ => format!(
            "uniform `{}`-unit integer grid",
            spec.grid.modulus.unwrap_or(1)
        ),
    };
    format!(
        "# {family}\n\n\
         Scaffolded with Runebender using the **{}** design standard (`{} UPM`, {grid_desc}).\n\n\
         ## Source\n\n\
         - Editable source: `sources/{slug}.lilufo/`\n\
         - Design tokens and zones: `sources/{slug}.lilufo/design.json`\n\
         - Design brief: `sources/{slug}.lilufo/DESIGN.md`\n\n\
         ## Commands\n\n\
         ```sh\n\
         runebender sources/{slug}.lilufo\n\
         runebender info sources/{slug}.lilufo\n\
         runebender compile sources/{slug}.lilufo --out fonts/{slug}.ttf\n\
         runebender qa sources/{slug}.lilufo\n\
         ```\n",
        spec.name, spec.upm
    )
}

/// Create a new `.lilufo` package or font repository initialized to a [`DesignStandard`].
pub(in crate::cli) fn init_command(args: &InitArgs) -> CommandResult {
    let standard: DesignStandard = args.standard.parse().map_err(CliError::usage)?;
    let family = derive_family_name(&args.path, args.family.as_deref());
    let style = if args.style.trim().is_empty() {
        "Regular"
    } else {
        args.style.trim()
    };
    let spec = standard.spec();

    if is_direct_lilufo_package(&args.path) {
        if args.path.exists() {
            return Err(CliError::usage(format!(
                "{}: destination already exists",
                args.path.display()
            )));
        }
        if let Some(parent) = args.path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(CliError::failed)?;
        }
        let mut project = build_project(&args.path, &family, style, standard, args.minimal)?;
        let glyph_count = project.glyph_names().count();
        project.save_as(&args.path).map_err(CliError::failed)?;

        let mut text = String::new();
        push_line!(
            text,
            "Initialized {} ({}, {} UPM, {} glyphs) at {}",
            family,
            spec.name,
            spec.upm,
            glyph_count,
            args.path.display()
        );
        return Ok(CommandOutput::new(
            json!({
                "ok": true,
                "mode": "package",
                "standard": standard.id(),
                "family": family,
                "style": style,
                "upm": spec.upm,
                "minimal": args.minimal,
                "glyphs": glyph_count,
                "path": args.path,
            }),
            text,
        ));
    }

    let slug = family_slug(&family);
    let sources_dir = args.path.join("sources");
    let package_path = sources_dir.join(format!("{slug}.lilufo"));
    if package_path.exists() {
        return Err(CliError::usage(format!(
            "{}: destination already exists",
            package_path.display()
        )));
    }
    std::fs::create_dir_all(&sources_dir).map_err(CliError::failed)?;

    let mut project = build_project(&package_path, &family, style, standard, args.minimal)?;
    let glyph_count = project.glyph_names().count();
    project.save_as(&package_path).map_err(CliError::failed)?;

    let gitignore_path = args.path.join(".gitignore");
    if !gitignore_path.exists() {
        std::fs::write(&gitignore_path, ".local-specimens/\nfonts/\n.DS_Store\n")
            .map_err(CliError::failed)?;
    }

    let readme_path = args.path.join("README.md");
    if !readme_path.exists() {
        let readme = repository_readme(&family, &slug, standard);
        std::fs::write(&readme_path, readme).map_err(CliError::failed)?;
    }

    let mut text = String::new();
    push_line!(
        text,
        "Initialized {} repository ({}, {} UPM, {} glyphs) at {}",
        family,
        spec.name,
        spec.upm,
        glyph_count,
        args.path.display()
    );
    push_line!(text, "  source: {}", package_path.display());
    Ok(CommandOutput::new(
        json!({
            "ok": true,
            "mode": "repository",
            "standard": standard.id(),
            "family": family,
            "style": style,
            "upm": spec.upm,
            "minimal": args.minimal,
            "glyphs": glyph_count,
            "root": args.path,
            "source": package_path,
            "gitignore": gitignore_path,
            "readme": readme_path,
        }),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_creates_lilufo_package_for_font_garden_with_design_system() {
        let scratch = tempfile::tempdir().unwrap();
        let pkg = scratch.path().join("GardenSans.lilufo");
        let args = InitArgs {
            path: pkg.clone(),
            standard: "font-garden".into(),
            family: None,
            style: "Regular".into(),
            minimal: true,
        };
        let out = init_command(&args).unwrap();
        assert_eq!(out.value["ok"], true);
        assert_eq!(out.value["mode"], "package");
        assert_eq!(out.value["standard"], "font-garden");
        assert_eq!(out.value["upm"], 1024);
        assert_eq!(out.value["glyphs"], 2);
        assert!(pkg.join("font.json").is_file());
        assert!(pkg.join("style.json").is_file());
        assert!(pkg.join("design.json").is_file());
        assert!(pkg.join("DESIGN.md").is_file());

        let font_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(pkg.join("font.json")).unwrap()).unwrap();
        assert_eq!(font_json["upm"], 1024);
        assert_eq!(font_json["vendor_id"], "FGDN");
        let design_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(pkg.join("design.json")).unwrap())
                .unwrap();
        assert_eq!(design_json["grid"]["structure_step"], 8);
        assert_eq!(design_json["grid"]["optical_step"], 2);
        assert_eq!(design_json["grid"]["allow_off_grid_handles"], false);
        let reopened = Project::load(&pkg).unwrap();
        assert_eq!(
            DesignStandard::detect_for_project(&reopened),
            DesignStandard::FontGarden
        );
    }

    #[test]
    fn init_creates_repository_for_google_fonts_standard() {
        let scratch = tempfile::tempdir().unwrap();
        let repo = scratch.path().join("my-font-repo");
        let args = InitArgs {
            path: repo.clone(),
            standard: "google-fonts".into(),
            family: Some("My Sans".into()),
            style: "Regular".into(),
            minimal: false,
        };
        let out = init_command(&args).unwrap();
        assert_eq!(out.value["ok"], true);
        assert_eq!(out.value["mode"], "repository");
        assert_eq!(out.value["standard"], "google-fonts");
        assert_eq!(out.value["upm"], 1000);
        assert_eq!(out.value["glyphs"], 324);

        let pkg = repo.join("sources/MySans.lilufo");
        assert!(pkg.join("font.json").is_file());
        assert!(pkg.join("design.json").is_file());
        assert!(repo.join(".gitignore").is_file());
        assert!(repo.join("README.md").is_file());

        let gitignore = std::fs::read_to_string(repo.join(".gitignore")).unwrap();
        assert!(gitignore.contains(".local-specimens/"));
        assert!(gitignore.contains("fonts/"));
        let font_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(pkg.join("font.json")).unwrap()).unwrap();
        assert_eq!(font_json["upm"], 1000);
        let design_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(pkg.join("design.json")).unwrap())
                .unwrap();
        assert_eq!(design_json["grid"]["modulus"], 1);
        assert!(design_json["grid"].get("structure_step").is_none());
        let reopened = Project::load(&pkg).unwrap();
        assert_eq!(
            DesignStandard::detect_for_project(&reopened),
            DesignStandard::GoogleFonts
        );
    }
}
