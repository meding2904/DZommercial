//! Catalogue search: synonym expansion and a deterministic relevance order.
//!
//! The query is widened with the rows in `storeops_search_synonyms` (one term
//! per cell, comma, semicolon or newline separated), the active products are
//! fetched with a single `LIKE` pass and then ranked: exact name, name prefix,
//! name contains, description contains. Synonym hits score half of the same
//! tier so the query the customer typed always wins a tie.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Query, State};
use axum::response::Response;
use axum::routing::get;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem_fields};
use azahar_httpapi::{AppState, CurrentLanguage};
use libsql::{Connection, Value};
use serde::Serialize;
use serde_json::json;

use crate::helpers;

const SEARCH_PATH: &str = "/api/plugins/storeops/search";

const DEFAULT_LIMIT: i64 = 20;
const MAX_LIMIT: i64 = 50;
/// Rows fetched before ranking; the table is small, so one pass is enough.
const CANDIDATE_LIMIT: i64 = 500;
const MAX_EXPANSIONS: usize = 8;

const EXACT_NAME: i64 = 100;
const NAME_PREFIX: i64 = 80;
const NAME_CONTAINS: i64 = 60;
const DESCRIPTION_CONTAINS: i64 = 40;

pub fn routes() -> Router<AppState> {
    Router::new().route(SEARCH_PATH, get(search))
}

/// One ranked hit; only the fields a result card renders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchResult {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub subtitle: String,
    pub price_cents: i64,
    pub image: String,
}

struct Scored {
    score: i64,
    result: SearchResult,
}

fn expansion_terms(expansion: &str) -> Vec<String> {
    expansion
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|term| !term.is_empty())
        .map(str::to_string)
        .collect()
}

/// Expansions of every synonym whose term is the whole query or one of its
/// words, deduplicated and capped at [`MAX_EXPANSIONS`].
#[must_use]
pub fn expand_query(query: &str, synonyms: &[(String, String)]) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = needle.split_whitespace().collect();
    let mut expansions: Vec<String> = Vec::new();
    for (term, expansion) in synonyms {
        let term = term.trim().to_lowercase();
        if term.is_empty() {
            continue;
        }
        if needle != term && !words.contains(&term.as_str()) {
            continue;
        }
        for candidate in expansion_terms(expansion) {
            let duplicate = candidate.eq_ignore_ascii_case(&needle)
                || expansions
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&candidate));
            if duplicate {
                continue;
            }
            expansions.push(candidate);
            if expansions.len() == MAX_EXPANSIONS {
                return expansions;
            }
        }
    }
    expansions
}

fn match_score(name: &str, description: &str, raw_term: &str) -> i64 {
    let lowered = raw_term.trim().to_lowercase();
    let term = lowered.as_str();
    if term.is_empty() {
        return 0;
    }
    if name == term {
        EXACT_NAME
    } else if name.starts_with(term) {
        NAME_PREFIX
    } else if name.contains(term) {
        NAME_CONTAINS
    } else if description.contains(term) {
        DESCRIPTION_CONTAINS
    } else {
        0
    }
}

/// Best score of the product for the query or any of its expansions.
#[must_use]
pub fn rank_score(name: &str, description: &str, query: &str, expansions: &[String]) -> i64 {
    let name = name.to_lowercase();
    let description = description.to_lowercase();
    let mut score = match_score(&name, &description, query);
    for expansion in expansions {
        score = score.max(match_score(&name, &description, expansion) / 2);
    }
    score
}

/// `LIKE` pattern with the wildcards in the term escaped.
fn like_pattern(term: &str) -> String {
    let mut pattern = String::with_capacity(term.len() + 2);
    pattern.push('%');
    for character in term.chars() {
        if matches!(character, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

fn parse_limit(value: Option<&str>) -> Result<i64, ApiProblem> {
    let Some(raw) = value else {
        return Ok(DEFAULT_LIMIT);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(DEFAULT_LIMIT);
    }
    match raw.parse::<i64>() {
        Ok(limit) if (1..=MAX_LIMIT).contains(&limit) => Ok(limit),
        _ => Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            HashMap::from([(
                "limit".to_string(),
                format!("Choose a limit from 1 to {MAX_LIMIT}."),
            )]),
        )),
    }
}

async fn synonyms(conn: &Connection) -> Result<Vec<(String, String)>, ApiProblem> {
    let mut rows = conn
        .query(
            "SELECT term, expansion FROM storeops_search_synonyms ORDER BY term",
            (),
        )
        .await
        .map_err(|_| internal_error())?;
    let mut synonyms = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        synonyms.push((
            row.get(0).map_err(|_| internal_error())?,
            row.get(1).map_err(|_| internal_error())?,
        ));
    }
    Ok(synonyms)
}

async fn candidates(
    conn: &Connection,
    terms: &[&str],
) -> Result<Vec<(SearchResult, String)>, ApiProblem> {
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let mut clauses = Vec::with_capacity(terms.len());
    let mut values = Vec::with_capacity(terms.len() * 2 + 1);
    for term in terms {
        clauses.push("(p.name LIKE ? ESCAPE '\\' OR p.description LIKE ? ESCAPE '\\')");
        let pattern = like_pattern(term);
        values.push(Value::Text(pattern.clone()));
        values.push(Value::Text(pattern));
    }
    values.push(Value::Integer(CANDIDATE_LIMIT));
    let sql = format!(
        "SELECT p.id, p.slug, p.name, p.subtitle, p.description, p.price_cents, p.image
         FROM products p
         WHERE p.active = 1 AND ({})
         LIMIT ?",
        clauses.join(" OR ")
    );
    let mut rows = conn
        .query(&sql, libsql::params_from_iter(values))
        .await
        .map_err(|_| internal_error())?;
    let mut products = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        let result = SearchResult {
            id: row.get(0).map_err(|_| internal_error())?,
            slug: row.get(1).map_err(|_| internal_error())?,
            name: row.get(2).map_err(|_| internal_error())?,
            subtitle: row.get(3).map_err(|_| internal_error())?,
            price_cents: row.get(5).map_err(|_| internal_error())?,
            image: row.get(6).map_err(|_| internal_error())?,
        };
        let description: String = row.get(4).map_err(|_| internal_error())?;
        products.push((result, description));
    }
    Ok(products)
}

/// `GET /api/plugins/storeops/search?q=&limit=20`.
async fn search(
    State(state): State<AppState>,
    current: CurrentLanguage,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiProblem> {
    helpers::ensure_plugin(&state)?;

    let limit = parse_limit(query.get("limit").map(String::as_str))?;
    let raw = query.get("q").map_or("", String::as_str).trim();
    if raw.is_empty() {
        return Ok(json_response(200, &json!({ "query": "", "results": [] })));
    }

    let conn = state.store.conn();
    let synonyms = synonyms(conn).await?;
    let expansions = expand_query(raw, &synonyms);
    let mut terms = Vec::with_capacity(expansions.len() + 1);
    terms.push(raw);
    terms.extend(expansions.iter().map(String::as_str));

    let mut scored: Vec<Scored> = candidates(conn, &terms)
        .await?
        .into_iter()
        .filter_map(|(result, description)| {
            let score = rank_score(&result.name, &description, raw, &expansions);
            (score > 0).then_some(Scored { score, result })
        })
        .collect();
    scored.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| {
                left.result
                    .name
                    .to_lowercase()
                    .cmp(&right.result.name.to_lowercase())
            })
            .then_with(|| left.result.id.cmp(&right.result.id))
    });
    scored.truncate(usize::try_from(limit).unwrap_or(0));
    let results: Vec<SearchResult> = scored.into_iter().map(|scored| scored.result).collect();

    Ok(json_response(
        200,
        &json!({ "query": raw, "language": current.0.code(), "results": results }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synonyms(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        rows.iter()
            .map(|(term, expansion)| ((*term).to_string(), (*expansion).to_string()))
            .collect()
    }

    #[test]
    fn expansion_matches_the_whole_query_or_one_word() {
        let rows = synonyms(&[
            ("serum", "serums, essence"),
            ("vitamin c", "ascorbic acid; brightening"),
            ("mask", "clay mask\nmud"),
        ]);
        assert_eq!(expand_query("serum", &rows), ["serums", "essence"]);
        assert_eq!(
            expand_query("Vitamin C", &rows),
            ["ascorbic acid", "brightening"]
        );
        assert_eq!(expand_query("night serum", &rows), ["serums", "essence"]);
        assert_eq!(expand_query("clay mask", &rows), ["mud"]);
        assert!(expand_query("cleanser", &rows).is_empty());
        assert!(expand_query("", &rows).is_empty());
    }

    #[test]
    fn expansion_skips_duplicates_and_the_query_itself() {
        let rows = synonyms(&[("serum", "serum, serums; SERUMS, essence")]);
        assert_eq!(expand_query("serum", &rows), ["serums", "essence"]);
    }

    #[test]
    fn ranking_orders_exact_prefix_contains_then_description() {
        assert_eq!(
            rank_score("Niacinamide Serum", "", "niacinamide serum", &[]),
            EXACT_NAME
        );
        assert_eq!(
            rank_score("Niacinamide Serum", "", "niacinamide", &[]),
            NAME_PREFIX
        );
        assert_eq!(
            rank_score("Niacinamide Serum", "", "serum", &[]),
            NAME_CONTAINS
        );
        assert_eq!(
            rank_score(
                "Niacinamide Serum",
                "Lightweight serum for oily skin",
                "oily",
                &[]
            ),
            DESCRIPTION_CONTAINS
        );
        assert_eq!(
            rank_score("Niacinamide Serum", "Lightweight serum", "mask", &[]),
            0
        );
    }

    #[test]
    fn ranking_halves_synonym_scores() {
        let expansions = ["vitamin c".to_string()];
        assert_eq!(
            rank_score("Vitamin C Serum", "", "glow", &expansions),
            NAME_PREFIX / 2
        );
        assert_eq!(
            rank_score(
                "Brightening Drops",
                "A vitamin C serum",
                "glow",
                &expansions
            ),
            DESCRIPTION_CONTAINS / 2
        );
        assert_eq!(
            rank_score("Hydrating Mask", "vitamin c base", "glow", &expansions),
            DESCRIPTION_CONTAINS / 2
        );
    }

    #[test]
    fn exact_name_beats_a_synonym_prefix() {
        let expansions = ["glow".to_string()];
        let exact = rank_score("Glow", "", "glow", &expansions);
        let synonym = rank_score("Glow Essence", "", "serum", &expansions);
        assert_eq!(exact, EXACT_NAME);
        assert_eq!(synonym, NAME_PREFIX / 2);
        assert!(exact > synonym);
    }

    #[test]
    fn like_pattern_escapes_wildcards() {
        assert_eq!(like_pattern("50%_off"), "%50\\%\\_off%");
        assert_eq!(like_pattern("C:\\path"), "%C:\\\\path%");
    }

    #[test]
    fn limit_defaults_and_bounds() {
        assert_eq!(parse_limit(None).expect("default"), 20);
        assert_eq!(parse_limit(Some("")).expect("blank"), 20);
        assert_eq!(parse_limit(Some(" 1 ")).expect("one"), 1);
        assert_eq!(parse_limit(Some("50")).expect("fifty"), 50);
        for rejected in ["0", "-1", "51", "abc", "2.5"] {
            let problem = parse_limit(Some(rejected)).expect_err(rejected);
            assert_eq!(problem.status, 422);
            assert_eq!(problem.code, "validation_error");
        }
    }
}
