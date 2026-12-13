use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::search::tokenizer::{
    expand_synonyms, is_stopword, normalize_identifier, stem, tokenize, tokenize_base_stemmed,
};

const BM25_K1: f64 = 1.2;
const STOPWORD_WEIGHT: f64 = 0.2;
const SYNONYM_WEIGHT: f64 = 0.55;
const FUZZY_WEIGHT: f64 = 0.55;
const STEM_MATCH_FACTOR: f64 = 0.95;
const NOISE_FLOOR: f64 = 0.05;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldSpec {
    pub name: String,
    pub weight: f64,
    pub b: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexDocument {
    pub id: String,
    pub primary_name: String,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub id: String,
    pub score: f64,
    pub matched_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldTf {
    pub field_idx: u16,
    pub tf: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Posting {
    pub doc_idx: u32,
    pub field_tfs: Vec<FieldTf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexedDocMeta {
    id: String,
    primary_name: String,
    primary_normalized: String,
    primary_leaf_normalized: String,
    field_lengths: Vec<u32>,
    primary_tokens: Vec<String>,
    high_field_tokens: Vec<(u16, Vec<String>)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VocabEntry {
    term: String,
    char_mask: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BM25FInvertedIndex {
    field_specs: Vec<FieldSpec>,
    avg_field_lengths: Vec<f64>,
    docs: Vec<IndexedDocMeta>,
    postings: HashMap<String, Vec<Posting>>,
    vocab_by_len: BTreeMap<usize, Vec<VocabEntry>>,
    trigrams: HashMap<u32, Vec<u32>>,
}

impl BM25FInvertedIndex {
    /// Builds a BM25F inverted index over `docs` using `field_specs`.
    pub fn build(field_specs: Vec<FieldSpec>, docs: &[IndexDocument]) -> Self {
        let num_fields = field_specs.len();
        let num_docs = docs.len();

        let mut field_len_sums = vec![0u64; num_fields];
        let mut doc_metas = Vec::with_capacity(num_docs);

        // Per-term accumulation: term -> Vec<(doc_idx, field_idx, tf)>
        let mut term_acc: HashMap<String, Vec<(u32, u16, u32)>> = HashMap::new();

        for (doc_idx_usize, doc) in docs.iter().enumerate() {
            let doc_idx = doc_idx_usize as u32;
            let mut field_lengths = vec![0u32; num_fields];
            let mut high_field_tokens = Vec::new();

            for (field_idx, spec) in field_specs.iter().enumerate() {
                let text = doc.fields.get(field_idx).map(String::as_str).unwrap_or("");
                let tokens = tokenize(text);
                field_lengths[field_idx] = tokens.len() as u32;
                field_len_sums[field_idx] += tokens.len() as u64;

                if spec.weight >= 1.5 && !text.is_empty() {
                    let seq: Vec<String> = tokenize_base_stemmed(text)
                        .into_iter()
                        .filter(|t| !is_stopword(t))
                        .take(64)
                        .collect();
                    if !seq.is_empty() {
                        high_field_tokens.push((field_idx as u16, seq));
                    }
                }

                let mut raw_counts: HashMap<String, u32> = HashMap::new();
                let mut stem_counts: HashMap<String, u32> = HashMap::new();

                for tok in tokens {
                    let st = stem(&tok);
                    *raw_counts.entry(tok.clone()).or_insert(0) += 1;
                    if st != tok {
                        *stem_counts.entry(st).or_insert(0) += 1;
                    }
                }

                let f_idx = field_idx as u16;
                for (raw_term, tf) in raw_counts {
                    term_acc
                        .entry(raw_term)
                        .or_default()
                        .push((doc_idx, f_idx, tf));
                }
                for (stem_term, tf) in stem_counts {
                    term_acc
                        .entry(stem_term)
                        .or_default()
                        .push((doc_idx, f_idx, tf));
                }
            }

            let primary_normalized = normalize_identifier(&doc.primary_name);
            let leaf = extract_primary_leaf(&doc.primary_name);
            let primary_leaf_normalized = normalize_identifier(leaf);
            let primary_tokens: Vec<String> = tokenize_base_stemmed(&doc.primary_name)
                .into_iter()
                .filter(|t| !is_stopword(t))
                .collect();

            // Index the separator-stripped primary leaf on field 0 if it differs from single tokens,
            // allowing compound queries like `createPullRequest` to hit `create_pull_request` in O(1).
            if num_fields > 0 && primary_leaf_normalized.len() >= 4 && primary_tokens.len() > 1 {
                let entries = term_acc.entry(primary_leaf_normalized.clone()).or_default();
                let already_present = entries
                    .last()
                    .is_some_and(|&(d, f, _)| d == doc_idx && f == 0);
                if !already_present {
                    entries.push((doc_idx, 0, 1));
                }
            }

            doc_metas.push(IndexedDocMeta {
                id: doc.id.clone(),
                primary_name: doc.primary_name.clone(),
                primary_normalized,
                primary_leaf_normalized,
                field_lengths,
                primary_tokens,
                high_field_tokens,
            });
        }

        let avg_field_lengths = if num_docs == 0 {
            vec![0.0; num_fields]
        } else {
            field_len_sums
                .iter()
                .map(|&sum| sum as f64 / num_docs as f64)
                .collect()
        };

        let mut postings: HashMap<String, Vec<Posting>> = HashMap::with_capacity(term_acc.len());
        let mut vocab_by_len: BTreeMap<usize, Vec<VocabEntry>> = BTreeMap::new();
        let mut trigrams: HashMap<u32, Vec<u32>> = HashMap::new();

        for (term, occurrences) in term_acc {
            let mut doc_postings: Vec<Posting> = Vec::new();
            for (doc_idx, field_idx, tf) in occurrences {
                if let Some(last) = doc_postings.last_mut() {
                    if last.doc_idx == doc_idx {
                        if let Some(ftf) =
                            last.field_tfs.iter_mut().find(|x| x.field_idx == field_idx)
                        {
                            ftf.tf += tf;
                        } else {
                            last.field_tfs.push(FieldTf { field_idx, tf });
                        }
                        continue;
                    }
                }
                doc_postings.push(Posting {
                    doc_idx,
                    field_tfs: vec![FieldTf { field_idx, tf }],
                });
            }

            let term_len = term.len();
            if (4..=48).contains(&term_len) && term.is_ascii() {
                let entry_idx = {
                    let bucket = vocab_by_len.entry(term_len).or_default();
                    let idx = bucket.len();
                    bucket.push(VocabEntry {
                        term: term.clone(),
                        char_mask: ascii_char_mask(term.as_bytes()),
                    });
                    idx
                };

                if term_len >= 6 && entry_idx < (1 << 20) && term_len < 4096 {
                    let packed = ((term_len as u32) << 20) | (entry_idx as u32);
                    let bytes = term.as_bytes();
                    let mut seen_tris = [0u32; 48];
                    let mut seen_count = 0usize;
                    for w in bytes.windows(3) {
                        let tri = pack_trigram(w[0], w[1], w[2]);
                        if !seen_tris[..seen_count].contains(&tri) {
                            if seen_count < seen_tris.len() {
                                seen_tris[seen_count] = tri;
                                seen_count += 1;
                            }
                            trigrams.entry(tri).or_default().push(packed);
                        }
                    }
                }
            }

            postings.insert(term, doc_postings);
        }

        Self {
            field_specs,
            avg_field_lengths,
            docs: doc_metas,
            postings,
            vocab_by_len,
            trigrams,
        }
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// Searches the index for `query`, returning up to `limit` hits sorted by descending score.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        if limit == 0 || self.docs.is_empty() {
            return Vec::new();
        }

        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }

        let raw_tokens = tokenize(trimmed);
        if raw_tokens.is_empty() {
            return Vec::new();
        }

        let has_non_stopword = raw_tokens.iter().any(|t| !is_stopword(t));
        let n_docs = self.docs.len();

        let mut scores = vec![0.0f64; n_docs];
        let mut has_non_stop_match = vec![false; n_docs];
        let mut matched_field_masks = vec![0u64; n_docs];
        let mut touched_docs: Vec<usize> = Vec::with_capacity(64);
        let mut is_touched = vec![false; n_docs];

        let mut group_best = vec![0.0f64; n_docs];
        let mut group_fields = vec![0u64; n_docs];
        let mut group_touched: Vec<usize> = Vec::with_capacity(64);

        let mut seen_query_terms: Vec<String> = Vec::with_capacity(raw_tokens.len());

        for q_raw in &raw_tokens {
            if seen_query_terms.contains(q_raw) {
                continue;
            }
            seen_query_terms.push(q_raw.clone());

            let q_is_stop = is_stopword(q_raw);
            let q_weight = if has_non_stopword && q_is_stop {
                STOPWORD_WEIGHT
            } else {
                1.0
            };

            let q_stem = stem(q_raw);
            let mut exact_df = 0usize;

            // 1. Score exact & stemmed postings (using union/max to prevent double-counting).
            let stem_postings = self.postings.get(&q_stem);
            let raw_postings = if &q_stem != q_raw {
                self.postings.get(q_raw)
            } else {
                None
            };

            if let Some(sp) = stem_postings {
                exact_df = exact_df.max(sp.len());
                let idf = bm25_idf(n_docs, sp.len());
                let factor = if &q_stem == q_raw {
                    q_weight
                } else {
                    q_weight * STEM_MATCH_FACTOR
                };
                self.accumulate_postings_max(
                    sp,
                    idf,
                    factor,
                    &mut group_best,
                    &mut group_fields,
                    &mut group_touched,
                );
            }

            if let Some(rp) = raw_postings {
                exact_df = exact_df.max(rp.len());
                let idf_df = stem_postings.map_or(rp.len(), |sp| sp.len());
                let idf = bm25_idf(n_docs, idf_df);
                self.accumulate_postings_max(
                    rp,
                    idf,
                    q_weight,
                    &mut group_best,
                    &mut group_fields,
                    &mut group_touched,
                );
            }

            // 2. Synonym expansion at dampened weight (0.55x) for non-stopwords.
            if !q_is_stop {
                let mut syns: Vec<&str> = expand_synonyms(q_raw).to_vec();
                if syns.is_empty() && q_stem != *q_raw {
                    syns = expand_synonyms(&q_stem).to_vec();
                }

                for syn in syns {
                    let syn_stem = stem(syn);
                    let syn_stem_postings = self.postings.get(&syn_stem);
                    let syn_raw_postings = if syn_stem != syn {
                        self.postings.get(syn)
                    } else {
                        None
                    };

                    if let Some(sp) = syn_stem_postings {
                        let idf = bm25_idf(n_docs, sp.len());
                        self.accumulate_postings_max(
                            sp,
                            idf,
                            q_weight * SYNONYM_WEIGHT,
                            &mut group_best,
                            &mut group_fields,
                            &mut group_touched,
                        );
                    }
                    if let Some(rp) = syn_raw_postings {
                        let idf_df = syn_stem_postings.map_or(rp.len(), |sp| sp.len());
                        let idf = bm25_idf(n_docs, idf_df);
                        self.accumulate_postings_max(
                            rp,
                            idf,
                            q_weight * SYNONYM_WEIGHT,
                            &mut group_best,
                            &mut group_fields,
                            &mut group_touched,
                        );
                    }
                }

                // 3. Bounded Damerau-Levenshtein fuzzy lookup when exact postings are absent or very rare.
                let trigger_fuzzy =
                    q_raw.len() >= 4 && (exact_df == 0 || (exact_df <= 1 && n_docs >= 100));
                if trigger_fuzzy {
                    let fuzzy_matches = self.fuzzy_lookup(q_raw);
                    for (matched_term, dist) in fuzzy_matches {
                        let damp = q_weight * (FUZZY_WEIGHT / dist as f64);
                        let matched_stem = stem(&matched_term);

                        if let Some(rp) = self.postings.get(&matched_term) {
                            let idf = bm25_idf(n_docs, rp.len());
                            self.accumulate_postings_max(
                                rp,
                                idf,
                                damp,
                                &mut group_best,
                                &mut group_fields,
                                &mut group_touched,
                            );
                        }
                        if matched_stem != matched_term {
                            if let Some(sp) = self.postings.get(&matched_stem) {
                                let idf = bm25_idf(n_docs, sp.len());
                                self.accumulate_postings_max(
                                    sp,
                                    idf,
                                    damp * STEM_MATCH_FACTOR,
                                    &mut group_best,
                                    &mut group_fields,
                                    &mut group_touched,
                                );
                            }
                        }
                    }
                }
            }

            // Flush group_best into overall document scores.
            for &doc_idx in &group_touched {
                let s = group_best[doc_idx];
                if s > 0.0 {
                    scores[doc_idx] += s;
                    matched_field_masks[doc_idx] |= group_fields[doc_idx];
                    if !q_is_stop {
                        has_non_stop_match[doc_idx] = true;
                    }
                    if !is_touched[doc_idx] {
                        is_touched[doc_idx] = true;
                        touched_docs.push(doc_idx);
                    }
                }
                group_best[doc_idx] = 0.0;
                group_fields[doc_idx] = 0;
            }
            group_touched.clear();
        }

        // 4. Exact & normalized identifier boost + prefix boost on `primary_name`.
        if has_non_stopword {
            let norm_query = normalize_identifier(trimmed);
            let chunk_norms: Vec<String> = trimmed
                .split(|c: char| c.is_whitespace() || c == '/' || c == ':')
                .map(normalize_identifier)
                .filter(|s| s.len() >= 4 && !is_stopword(s))
                .collect();

            if norm_query.len() >= 3 || !chunk_norms.is_empty() {
                for (doc_idx, doc) in self.docs.iter().enumerate() {
                    let mut id_boost = 0.0;

                    if !norm_query.is_empty() {
                        if doc.primary_normalized == norm_query {
                            id_boost = 8.0;
                        } else if doc.primary_leaf_normalized == norm_query {
                            id_boost = 6.5;
                        } else if norm_query.len() >= 3 {
                            if doc.primary_leaf_normalized.starts_with(&norm_query)
                                && !doc.primary_leaf_normalized.is_empty()
                            {
                                let ratio = norm_query.len() as f64
                                    / doc.primary_leaf_normalized.len() as f64;
                                id_boost = 3.5 * ratio;
                            } else if doc.primary_normalized.starts_with(&norm_query)
                                && !doc.primary_normalized.is_empty()
                            {
                                let ratio =
                                    norm_query.len() as f64 / doc.primary_normalized.len() as f64;
                                id_boost = 3.0 * ratio;
                            }
                        }
                    }

                    if id_boost == 0.0 {
                        for chunk in &chunk_norms {
                            if doc.primary_leaf_normalized == *chunk {
                                id_boost = 5.0;
                                break;
                            } else if doc.primary_normalized == *chunk {
                                id_boost = 5.5;
                                break;
                            }
                        }
                    }

                    if id_boost > 0.0 {
                        scores[doc_idx] += id_boost;
                        has_non_stop_match[doc_idx] = true;
                        if !self.field_specs.is_empty() {
                            matched_field_masks[doc_idx] |= 1;
                        }
                        if !is_touched[doc_idx] {
                            is_touched[doc_idx] = true;
                            touched_docs.push(doc_idx);
                        }
                    }
                }
            }
        }

        // 5. Adjacent bigram / phrase proximity bonus on candidate documents.
        let q_seq: Vec<String> = tokenize_base_stemmed(trimmed)
            .into_iter()
            .filter(|t| !is_stopword(t))
            .collect();

        if q_seq.len() >= 2 {
            let bigrams: Vec<(&str, &str)> = q_seq
                .windows(2)
                .filter(|w| w[0] != w[1])
                .map(|w| (w[0].as_str(), w[1].as_str()))
                .collect();

            if !bigrams.is_empty() {
                for &doc_idx in &touched_docs {
                    if has_non_stopword && !has_non_stop_match[doc_idx] {
                        continue;
                    }
                    let doc = &self.docs[doc_idx];
                    let mut bigram_bonus = 0.0;

                    for &(a, b) in &bigrams {
                        if has_adjacent_bigram(&doc.primary_tokens, a, b) {
                            bigram_bonus += 1.8;
                        } else {
                            let mut field_hit = false;
                            for (field_idx, f_tokens) in &doc.high_field_tokens {
                                if has_adjacent_bigram(f_tokens, a, b) {
                                    bigram_bonus += 0.8;
                                    if (*field_idx as usize) < 64 {
                                        matched_field_masks[doc_idx] |= 1u64 << *field_idx;
                                    }
                                    field_hit = true;
                                    break;
                                }
                            }
                            if !field_hit && has_synonym_bigram(&doc.primary_tokens, a, b) {
                                bigram_bonus += 0.9;
                            }
                        }
                    }

                    scores[doc_idx] += bigram_bonus;
                }
            }
        }

        // 6. Collect hits above noise floor and sort deterministically.
        let mut hits: Vec<(usize, f64)> = Vec::with_capacity(touched_docs.len());
        for &doc_idx in &touched_docs {
            if has_non_stopword && !has_non_stop_match[doc_idx] {
                continue;
            }
            let score = scores[doc_idx];
            if score >= NOISE_FLOOR {
                hits.push((doc_idx, score));
            }
        }

        hits.sort_by(|&(idx_a, score_a), &(idx_b, score_b)| {
            score_b
                .total_cmp(&score_a)
                .then_with(|| self.docs[idx_a].id.cmp(&self.docs[idx_b].id))
        });

        hits.into_iter()
            .take(limit)
            .map(|(doc_idx, score)| {
                let mask = matched_field_masks[doc_idx];
                let mut matched_fields = Vec::new();
                for (i, spec) in self.field_specs.iter().enumerate() {
                    if i < 64 && (mask & (1u64 << i)) != 0 {
                        matched_fields.push(spec.name.clone());
                    }
                }
                SearchHit {
                    id: self.docs[doc_idx].id.clone(),
                    score,
                    matched_fields,
                }
            })
            .collect()
    }

    fn accumulate_postings_max(
        &self,
        postings: &[Posting],
        idf: f64,
        weight_mult: f64,
        group_best: &mut [f64],
        group_fields: &mut [u64],
        group_touched: &mut Vec<usize>,
    ) {
        if weight_mult <= 0.0 || idf <= 0.0 {
            return;
        }

        for posting in postings {
            let doc_idx = posting.doc_idx as usize;
            let doc = &self.docs[doc_idx];

            let mut tf_norm_sum = 0.0;
            let mut field_mask = 0u64;

            for ftf in &posting.field_tfs {
                let f_idx = ftf.field_idx as usize;
                let Some(spec) = self.field_specs.get(f_idx) else {
                    continue;
                };
                if spec.weight <= 0.0 || ftf.tf == 0 {
                    continue;
                }

                let avg_len = self.avg_field_lengths.get(f_idx).copied().unwrap_or(0.0);
                let doc_len = doc.field_lengths.get(f_idx).copied().unwrap_or(0) as f64;
                let norm = if avg_len > 0.0 && doc_len > 0.0 {
                    (1.0 - spec.b) + spec.b * (doc_len / avg_len)
                } else {
                    1.0
                };
                let denom = norm.max(1e-9);
                tf_norm_sum += (spec.weight * ftf.tf as f64) / denom;

                if f_idx < 64 {
                    field_mask |= 1u64 << f_idx;
                }
            }

            if tf_norm_sum <= 0.0 {
                continue;
            }

            let bm25_tf = (tf_norm_sum * (BM25_K1 + 1.0)) / (tf_norm_sum + BM25_K1);
            let term_score = idf * bm25_tf * weight_mult;

            if group_best[doc_idx] == 0.0 && group_fields[doc_idx] == 0 {
                group_touched.push(doc_idx);
            }
            if term_score > group_best[doc_idx] {
                group_best[doc_idx] = term_score;
            }
            group_fields[doc_idx] |= field_mask;
        }
    }

    fn fuzzy_lookup(&self, query_term: &str) -> Vec<(String, usize)> {
        if !query_term.is_ascii() {
            return Vec::new();
        }
        let q_bytes = query_term.as_bytes();
        let q_len = q_bytes.len();
        let max_dist = match q_len {
            0..=3 => return Vec::new(),
            4..=6 => 1,
            _ => 2,
        };

        let q_mask = ascii_char_mask(q_bytes);
        let min_len = q_len.saturating_sub(max_dist).max(4);
        let max_len = q_len + max_dist;

        let mut best_dist = usize::MAX;
        let mut candidates: Vec<(String, usize, usize)> = Vec::new();

        // For len >= 11 with max_dist == 2, even 2 adjacent transpositions leave >= 1 trigram intact.
        if q_len >= 11 && !self.trigrams.is_empty() {
            let mut seen_packed: Vec<u32> = Vec::new();
            for w in q_bytes.windows(3) {
                let tri = pack_trigram(w[0], w[1], w[2]);
                if let Some(list) = self.trigrams.get(&tri) {
                    for &packed in list {
                        let cand_len = (packed >> 20) as usize;
                        if cand_len < min_len || cand_len > max_len {
                            continue;
                        }
                        if seen_packed.contains(&packed) {
                            continue;
                        }
                        seen_packed.push(packed);

                        let entry_idx = (packed & ((1 << 20) - 1)) as usize;
                        if let Some(entry) = self
                            .vocab_by_len
                            .get(&cand_len)
                            .and_then(|v| v.get(entry_idx))
                        {
                            self.eval_fuzzy_entry(
                                q_bytes,
                                q_mask,
                                max_dist,
                                entry,
                                &mut best_dist,
                                &mut candidates,
                            );
                        }
                    }
                }
            }
        } else {
            for len in min_len..=max_len {
                if let Some(bucket) = self.vocab_by_len.get(&len) {
                    for entry in bucket {
                        self.eval_fuzzy_entry(
                            q_bytes,
                            q_mask,
                            max_dist,
                            entry,
                            &mut best_dist,
                            &mut candidates,
                        );
                    }
                }
            }
        }

        if candidates.is_empty() {
            return Vec::new();
        }

        // Keep only best-distance matches (top 3 by df) so fuzzy expansion stays crisp and non-noisy.
        candidates.retain(|&(_, d, _)| d == best_dist);
        candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        candidates
            .into_iter()
            .take(3)
            .map(|(term, dist, _)| (term, dist))
            .collect()
    }

    fn eval_fuzzy_entry(
        &self,
        q_bytes: &[u8],
        q_mask: u32,
        max_dist: usize,
        entry: &VocabEntry,
        best_dist: &mut usize,
        candidates: &mut Vec<(String, usize, usize)>,
    ) {
        let missing_from_w = (q_mask & !entry.char_mask).count_ones() as usize;
        let missing_from_q = (entry.char_mask & !q_mask).count_ones() as usize;
        if missing_from_w > max_dist || missing_from_q > max_dist {
            return;
        }

        let effective_max = max_dist.min(*best_dist);
        if let Some(dist) =
            damerau_levenshtein_bounded(q_bytes, entry.term.as_bytes(), effective_max)
        {
            if dist > 0 && dist <= *best_dist {
                if dist < *best_dist {
                    *best_dist = dist;
                }
                let df = self.postings.get(&entry.term).map_or(0, Vec::len);
                candidates.push((entry.term.clone(), dist, df));
            }
        }
    }
}

fn bm25_idf(n_docs: usize, df: usize) -> f64 {
    if n_docs == 0 || df == 0 {
        return 0.0;
    }
    let n = n_docs as f64;
    let d = df as f64;
    (1.0 + (n - d + 0.5) / (d + 0.5)).ln()
}

fn extract_primary_leaf(primary_name: &str) -> &str {
    primary_name
        .rsplit(['/', ':'])
        .next()
        .unwrap_or(primary_name)
}

fn has_adjacent_bigram(tokens: &[String], a: &str, b: &str) -> bool {
    tokens.windows(2).any(|w| w[0] == a && w[1] == b)
}

fn has_synonym_bigram(tokens: &[String], a: &str, b: &str) -> bool {
    if tokens.len() < 2 {
        return false;
    }
    let a_syns = expand_synonyms(a);
    let b_syns = expand_synonyms(b);
    if a_syns.is_empty() && b_syns.is_empty() {
        return false;
    }

    tokens.windows(2).any(|w| {
        let match_a = w[0] == a || a_syns.iter().any(|s| stem(s) == w[0] || *s == w[0]);
        let match_b = w[1] == b || b_syns.iter().any(|s| stem(s) == w[1] || *s == w[1]);
        match_a && match_b
    })
}

fn ascii_char_mask(bytes: &[u8]) -> u32 {
    let mut mask = 0u32;
    for &b in bytes {
        if b.is_ascii_lowercase() {
            mask |= 1u32 << (b - b'a');
        } else if b.is_ascii_digit() {
            mask |= 1u32 << 26;
        } else {
            mask |= 1u32 << 27;
        }
    }
    mask
}

fn pack_trigram(a: u8, b: u8, c: u8) -> u32 {
    ((a as u32) << 16) | ((b as u32) << 8) | (c as u32)
}

/// Optimal String Alignment (restricted Damerau-Levenshtein) with bounded max distance.
/// Counts adjacent transpositions (`ab` <-> `ba`) as distance 1.
fn damerau_levenshtein_bounded(a: &[u8], b: &[u8], max_dist: usize) -> Option<usize> {
    let n = a.len();
    let m = b.len();
    if n.abs_diff(m) > max_dist {
        return None;
    }
    if n == 0 {
        return (m <= max_dist).then_some(m);
    }
    if m == 0 {
        return (n <= max_dist).then_some(n);
    }

    let width = m + 1;
    let mut dp = vec![0usize; (n + 1) * width];
    for i in 0..=n {
        dp[i * width] = i;
    }
    for (j, slot) in dp.iter_mut().enumerate().take(m + 1) {
        *slot = j;
    }

    for i in 1..=n {
        let mut row_min = usize::MAX;
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let del = dp[(i - 1) * width + j] + 1;
            let ins = dp[i * width + (j - 1)] + 1;
            let sub = dp[(i - 1) * width + (j - 1)] + cost;
            let mut val = del.min(ins).min(sub);

            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                let trans = dp[(i - 2) * width + (j - 2)] + 1;
                if trans < val {
                    val = trans;
                }
            }

            dp[i * width + j] = val;
            if val < row_min {
                row_min = val;
            }
        }
        if row_min > max_dist {
            return None;
        }
    }

    let dist = dp[n * width + m];
    (dist <= max_dist).then_some(dist)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_specs() -> Vec<FieldSpec> {
        vec![
            FieldSpec {
                name: "name".to_string(),
                weight: 4.0,
                b: 0.5,
            },
            FieldSpec {
                name: "server".to_string(),
                weight: 2.5,
                b: 0.3,
            },
            FieldSpec {
                name: "description".to_string(),
                weight: 1.5,
                b: 0.75,
            },
        ]
    }

    #[test]
    fn test_damerau_levenshtein_transposition() {
        assert_eq!(
            damerau_levenshtein_bounded(b"migratoin", b"migration", 1),
            Some(1)
        );
        assert_eq!(
            damerau_levenshtein_bounded(b"kubernets", b"kubernetes", 1),
            Some(1)
        );
        assert_eq!(
            damerau_levenshtein_bounded(b"zxqvbnm", b"kubernetes", 2),
            None
        );
    }

    #[test]
    fn test_exact_synonym_fuzzy_and_noise_floor() {
        let docs = vec![
            IndexDocument {
                id: "github/create_pull_request".to_string(),
                primary_name: "github/create_pull_request".to_string(),
                fields: vec![
                    "create_pull_request".to_string(),
                    "github".to_string(),
                    "Create a new pull request in a repository".to_string(),
                ],
            },
            IndexDocument {
                id: "k8s/get_pod_logs".to_string(),
                primary_name: "k8s/get_pod_logs".to_string(),
                fields: vec![
                    "get_pod_logs".to_string(),
                    "k8s".to_string(),
                    "Fetch logs from a Kubernetes pod".to_string(),
                ],
            },
            IndexDocument {
                id: "kubernetes/describe_pod".to_string(),
                primary_name: "kubernetes/describe_pod".to_string(),
                fields: vec![
                    "describe_pod".to_string(),
                    "kubernetes".to_string(),
                    "Inspect pod status in kubernetes".to_string(),
                ],
            },
        ];

        let idx = BM25FInvertedIndex::build(sample_specs(), &docs);
        assert_eq!(idx.len(), 3);
        assert!(!idx.is_empty());

        // Normalized identifier match
        let hits = idx.search("createPullRequest", 5);
        assert_eq!(hits[0].id, "github/create_pull_request");

        // Exact vs synonym-only ranking
        let k8s_hits = idx.search("k8s", 5);
        assert_eq!(k8s_hits[0].id, "k8s/get_pod_logs");
        assert!(k8s_hits[0].score > k8s_hits[1].score);

        // Typo match
        let typo_hits = idx.search("kubernets pod", 5);
        assert!(!typo_hits.is_empty());

        // Negative gibberish
        assert!(idx.search("zxqvbnm qwertyuiop asdfghjkl", 5).is_empty());
        assert!(idx.search("the zxqvbnm for qwertyuiop", 5).is_empty());
    }
}
