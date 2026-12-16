use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone)]
#[schemars(
    description = "A discrete, atomic, debatable claim distilled from one or more source statements"
)]
pub struct ExtractedStatement {
    /// The extracted claim, as concise as possible while staying debatable
    pub text: String,
    /// The speaker who made this claim. If the claim draws on statements
    /// from more than one source speaker, use the speaker of the primary
    /// source statement.
    pub speaker_id: String,
    /// Ids of the raw source `Statement`s this claim was drawn from, exactly
    /// as given in the input
    pub source_statement_ids: Vec<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
#[schemars(description = "The claims extracted from the provided statements")]
pub struct ExtractedStatementList {
    pub statements: Vec<ExtractedStatement>,
}
