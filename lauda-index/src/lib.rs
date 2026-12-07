pub mod candle_provider;
pub mod index;
pub mod parser;
pub mod scorer;
pub mod tokenizer;
pub mod vector_index;

pub use candle_provider::CandleEmbeddingProvider;
pub use index::{
    DynamicEmbeddingProvider, E5InstructionProvider, EmbeddingProvider, IndexedDoc, MessageIndex,
    SearchResult, SimpleCpuEmbeddingProvider, sanitize_passage_for_embedding,
};
pub use parser::{Query, QueryClause, is_stop_word, parse_query};
pub use scorer::{cosine_similarity, levenshtein_distance, score_bm25};
pub use tokenizer::{normalize, tokenize};
pub use vector_index::{FlatVectorIndex, dot_product, reciprocal_rank_fusion};
