use askama::Template;
use bon::Builder;
use rig_agent::completion::StructuredOutputError;
use rig_agent::extractor::ExtractorBuilder;
use rig_core::DynModel;
use rig_core::operation::Completion;
use sensemakar_types::statement_extraction::{ExtractedStatement, ExtractedStatementList};
use sensemakar_types::{StatementError, StatementList};
use thiserror::Error;

#[derive(Builder, Template)]
#[template(path = "statements/extract_statements.md")]
pub struct StatementExtractor {
    context: Option<String>,
    additional_instructions: Option<String>,
}

#[derive(Error, Debug)]
pub enum StatementExtractorError {
    #[error("Template Error {0}")]
    TemplateError(#[from] askama::Error),
    #[error("extractor error {0}")]
    RigExtractorError(#[from] Box<StructuredOutputError>),
    #[error("Statement serialization error {0}")]
    StatementSeializationError(#[from] StatementError),
}

impl StatementExtractor {
    pub async fn run_with_model<S>(
        &self,
        statement_list: S,
        model: impl Into<DynModel<Completion>>,
    ) -> Result<Vec<ExtractedStatement>, StatementExtractorError>
    where
        S: Into<StatementList>,
    {
        let template = self.render()?;
        let extractor = ExtractorBuilder::<ExtractedStatementList>::new(model)
            .append_preamble(&template)
            .retries(2)
            .build();

        let list: StatementList = statement_list.into();
        let statement_text = list.to_model_embed()?;

        let result = extractor
            .extract(statement_text)
            .await
            .map_err(Box::new)?
            .output;

        Ok(result.statements)
    }

    /// Runs extraction in batches of `batch_size` raw statements, since a
    /// single oversized call can stall or exceed the model's context. Unlike
    /// `ThemeExtractor::run_in_batches_with_model`, there's no cross-batch
    /// merge pass: batches are drawn from disjoint source statements, so
    /// within-batch duplicates aren't expected. A typical recording fits in
    /// one batch anyway; cross-batch near-duplicate claims on very long
    /// recordings are a known gap, not handled here.
    pub async fn run_in_batches_with_model<S>(
        &self,
        statement_list: S,
        model: DynModel<Completion>,
        batch_size: usize,
    ) -> Result<Vec<ExtractedStatement>, StatementExtractorError>
    where
        S: Into<StatementList>,
    {
        let list: StatementList = statement_list.into();
        let mut all_extracted = Vec::new();

        for group in list.statements.chunks(batch_size) {
            let extracted = self.run_with_model(group.to_vec(), model.clone()).await?;
            all_extracted.extend(extracted);
        }

        Ok(all_extracted)
    }
}

#[cfg(test)]
mod tests {
    use askama::Template;

    use crate::{
        statement_extraction::StatementExtractor,
        test_helpers::{test_model, test_statements},
    };

    #[test]
    fn prompt_includes_context_and_additional_instructions_when_set() {
        let extractor = StatementExtractor::builder()
            .context("These statements are from a survey form".to_string())
            .additional_instructions("Focus on claims about local services".to_string())
            .build();

        let rendered = extractor.render().unwrap();

        assert!(rendered.contains("These statements are from a survey form"));
        assert!(rendered.contains("Focus on claims about local services"));
    }

    #[test]
    fn prompt_omits_optional_sections_when_unset() {
        let extractor = StatementExtractor::builder().build();

        let rendered = extractor.render().unwrap();

        assert!(!rendered.contains("<Context>"));
        assert!(!rendered.contains("<AdditionalInstructions>"));
    }

    #[tokio::test]
    async fn test_extracts_debatable_claims_from_statements() {
        let extractor = StatementExtractor::builder()
            .context("These statements are from a survey form".to_string())
            .build();

        let statement_list = test_statements();
        let model = test_model();

        let extracted = extractor.run_with_model(statement_list, model).await;
        let extracted = extracted.unwrap();

        assert!(
            !extracted.is_empty(),
            "expected at least one extracted claim"
        );
        for claim in &extracted {
            assert!(
                !claim.source_statement_ids.is_empty(),
                "every claim should cite at least one source statement id"
            );
        }
    }

    #[tokio::test]
    async fn test_extracts_debatable_claims_in_batches() {
        let extractor = StatementExtractor::builder()
            .context("These statements are from a survey form".to_string())
            .build();

        let statement_list = test_statements();
        let model = test_model();

        let extracted = extractor
            .run_in_batches_with_model(statement_list, model, 2)
            .await;
        let extracted = extracted.unwrap();

        assert!(
            !extracted.is_empty(),
            "expected at least one extracted claim"
        );
    }
}
