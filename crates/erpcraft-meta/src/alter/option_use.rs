// SPDX-License-Identifier: AGPL-3.0-only
//! The fills and allowed losses of [`AlterOptions`], with a note of which ones the migration used,
//! so an option nothing needed is refused at the end.

use crate::alter::literal::check_literal;
use crate::alter::options::{AlterOptions, DataLoss, FillValue};
use crate::definition::Field;
use crate::error::MetaError;

/// The options, with a note of which ones the migration used.
pub(crate) struct OptionUse<'o> {
    options: &'o AlterOptions,
    fills_used: Vec<bool>,
    allow_used: Vec<bool>,
}

impl<'o> OptionUse<'o> {
    pub(crate) fn new(options: &'o AlterOptions) -> Self {
        Self {
            options,
            fills_used: vec![false; options.fills.len()],
            allow_used: vec![false; options.allow.len()],
        }
    }

    /// The value for `record_type.field`; a literal is checked against the field's type here, a
    /// copy by the caller, which knows the table it copies within.
    ///
    /// # Errors
    /// [`MetaError::MissingFill`] if none was given, [`MetaError::InvalidFill`] if a literal does
    /// not fit.
    pub(crate) fn fill(
        &mut self,
        record_type: &str,
        field: &Field,
    ) -> Result<FillValue, MetaError> {
        let found = self
            .options
            .fills
            .iter()
            .enumerate()
            .find(|(_, fill)| fill.record_type == record_type && fill.field == field.name);
        let Some((index, fill)) = found else {
            return Err(MetaError::MissingFill {
                record_type: record_type.to_owned(),
                field: field.name.clone(),
            });
        };
        mark(&mut self.fills_used, index);
        match &fill.value {
            FillValue::Default(literal) | FillValue::Backfill(literal) => {
                check_literal(record_type, field, literal)?;
            }
            FillValue::CopyFrom { .. } => {}
        }
        Ok(fill.value.clone())
    }

    /// Refuses `loss` unless the options allow it.
    ///
    /// # Errors
    /// [`MetaError::LossNotAllowed`] naming the change.
    pub(crate) fn require_allowed(&mut self, loss: DataLoss) -> Result<(), MetaError> {
        match self.options.allow.iter().position(|allowed| *allowed == loss) {
            Some(index) => {
                mark(&mut self.allow_used, index);
                Ok(())
            }
            None => Err(MetaError::LossNotAllowed(loss)),
        }
    }

    /// Refuses the first option the migration did not use. Renames need no note: each one is
    /// checked against both schemas before anything else, and one that passes is always used.
    ///
    /// # Errors
    /// [`MetaError::UnusedFill`] or [`MetaError::UnusedAllow`].
    pub(crate) fn finish(self) -> Result<(), MetaError> {
        let unused_fill = self.options.fills.iter().zip(&self.fills_used).find(|(_, used)| !**used);
        if let Some((fill, _)) = unused_fill {
            return Err(MetaError::UnusedFill {
                record_type: fill.record_type.clone(),
                field: fill.field.clone(),
            });
        }
        let unused_allow =
            self.options.allow.iter().zip(&self.allow_used).find(|(_, used)| !**used);
        match unused_allow {
            Some((loss, _)) => Err(MetaError::UnusedAllow(loss.clone())),
            None => Ok(()),
        }
    }
}

fn mark(used: &mut [bool], index: usize) {
    if let Some(flag) = used.get_mut(index) {
        *flag = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alter::literal::Literal;
    use crate::definition::FieldKind;

    fn use_of(options: &AlterOptions) -> OptionUse<'_> {
        OptionUse::new(options)
    }

    #[test]
    fn a_missing_fill_names_record_type_and_field() {
        let options = AlterOptions::new();
        let error = use_of(&options).fill("item", &Field::int("qty", "Qty")).unwrap_err();
        assert_eq!(
            error,
            MetaError::MissingFill { record_type: "item".to_owned(), field: "qty".to_owned() }
        );
    }

    #[test]
    fn a_fill_of_the_wrong_type_is_refused() {
        let options =
            AlterOptions::new().fill("item", "qty", FillValue::Default(Literal::Text("1".into())));
        let error = use_of(&options).fill("item", &Field::int("qty", "Qty")).unwrap_err();
        assert!(matches!(error, MetaError::InvalidFill { .. }), "{error:?}");
    }

    #[test]
    fn text_longer_than_the_field_is_refused() {
        let field = Field::new("code", "Code", FieldKind::Data { max_length: 2 });
        let options = AlterOptions::new().fill(
            "item",
            "code",
            FillValue::Backfill(Literal::Text("abc".into())),
        );
        let error = use_of(&options).fill("item", &field).unwrap_err();
        assert!(matches!(error, MetaError::InvalidFill { .. }), "{error:?}");
    }

    #[test]
    fn a_copy_is_handed_back_for_the_caller_to_check() {
        let copy = FillValue::CopyFrom { field: "code".to_owned() };
        let options = AlterOptions::new().fill("item", "sku", copy.clone());
        let value = use_of(&options).fill("item", &Field::data("sku", "SKU")).unwrap();
        assert_eq!(value, copy);
    }

    #[test]
    fn an_unused_option_is_refused() {
        let loss = DataLoss::DropField { record_type: "item".to_owned(), field: "qty".to_owned() };
        let options = AlterOptions::new().allow(loss.clone());
        assert_eq!(use_of(&options).finish(), Err(MetaError::UnusedAllow(loss)));
    }
}
