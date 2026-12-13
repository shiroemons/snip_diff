//! VS Code の既定テーマ `light_vs`・`dark_vs`（Light / Dark (Visual Studio)）の文字色の規則。
//!
//! scripts/gen-highlight-theme.sh で生成した。手で書き換えない。
//! 元のファイル: microsoft/vscode の extensions/theme-defaults/themes/light_vs.json・dark_vs.json
//! 元のコミット: fcd69c2b9364e21022493a158cb6421cffb60df4
//!
//! 元のファイルの使用許諾（MIT）:
//!
//! MIT License
//!
//! Copyright (c) 2015 - present Microsoft Corporation
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use super::theme::{Rule, ThemeRules};

/// Light (Visual Studio)。
pub(super) const LIGHT: ThemeRules = ThemeRules {
    default_foreground: 0x00_0000,
    rules: &[
        Rule {
            scopes: "meta.embedded, source.groovy.embedded, string meta.image.inline.markdown, variable.legacy.builtin.python",
            foreground: 0x00_0000,
        },
        Rule {
            scopes: "meta.diff.header",
            foreground: 0x00_0080,
        },
        Rule {
            scopes: "comment",
            foreground: 0x00_8000,
        },
        Rule {
            scopes: "constant.language",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "constant.numeric, variable.other.enummember, keyword.operator.plus.exponent, keyword.operator.minus.exponent",
            foreground: 0x09_8658,
        },
        Rule {
            scopes: "constant.regexp",
            foreground: 0x81_1f3f,
        },
        Rule {
            scopes: "entity.name.tag",
            foreground: 0x80_0000,
        },
        Rule {
            scopes: "entity.name.selector",
            foreground: 0x80_0000,
        },
        Rule {
            scopes: "entity.other.attribute-name",
            foreground: 0xe5_0000,
        },
        Rule {
            scopes: "entity.other.attribute-name.class.css, source.css entity.other.attribute-name.class, entity.other.attribute-name.id.css, entity.other.attribute-name.parent-selector.css, entity.other.attribute-name.parent.less, source.css entity.other.attribute-name.pseudo-class, entity.other.attribute-name.pseudo-element.css, source.css.less entity.other.attribute-name.id, entity.other.attribute-name.scss",
            foreground: 0x80_0000,
        },
        Rule {
            scopes: "invalid",
            foreground: 0xcd_3131,
        },
        Rule {
            scopes: "markup.bold",
            foreground: 0x00_0080,
        },
        Rule {
            scopes: "markup.heading",
            foreground: 0x80_0000,
        },
        Rule {
            scopes: "markup.italic",
            foreground: 0x80_0080,
        },
        Rule {
            scopes: "markup.inserted",
            foreground: 0x09_8658,
        },
        Rule {
            scopes: "markup.deleted",
            foreground: 0xa3_1515,
        },
        Rule {
            scopes: "markup.changed",
            foreground: 0x04_51a5,
        },
        Rule {
            scopes: "punctuation.definition.quote.begin.markdown, punctuation.definition.list.begin.markdown",
            foreground: 0x04_51a5,
        },
        Rule {
            scopes: "markup.inline.raw",
            foreground: 0x80_0000,
        },
        Rule {
            scopes: "punctuation.definition.tag",
            foreground: 0x80_0000,
        },
        Rule {
            scopes: "meta.preprocessor, entity.name.function.preprocessor",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "meta.preprocessor.string",
            foreground: 0xa3_1515,
        },
        Rule {
            scopes: "meta.preprocessor.numeric",
            foreground: 0x09_8658,
        },
        Rule {
            scopes: "meta.structure.dictionary.key.python",
            foreground: 0x04_51a5,
        },
        Rule {
            scopes: "storage",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "storage.type",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "storage.modifier, keyword.operator.noexcept",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "string, meta.embedded.assembly",
            foreground: 0xa3_1515,
        },
        Rule {
            scopes: "string.comment.buffered.block.pug, string.quoted.pug, string.interpolated.pug, string.unquoted.plain.in.yaml, string.unquoted.plain.out.yaml, string.unquoted.block.yaml, string.quoted.single.yaml, string.quoted.double.xml, string.quoted.single.xml, string.unquoted.cdata.xml, string.quoted.double.html, string.quoted.single.html, string.unquoted.html, string.quoted.single.handlebars, string.quoted.double.handlebars",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "string.regexp",
            foreground: 0x81_1f3f,
        },
        Rule {
            scopes: "punctuation.definition.template-expression.begin, punctuation.definition.template-expression.end, punctuation.section.embedded",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "meta.template.expression",
            foreground: 0x00_0000,
        },
        Rule {
            scopes: "support.constant.property-value, support.constant.font-name, support.constant.media-type, support.constant.media, constant.other.color.rgb-value, constant.other.rgb-value, support.constant.color",
            foreground: 0x04_51a5,
        },
        Rule {
            scopes: "support.type.vendored.property-name, support.type.property-name, source.css variable, source.coffee.embedded",
            foreground: 0xe5_0000,
        },
        Rule {
            scopes: "support.type.property-name.json",
            foreground: 0x04_51a5,
        },
        Rule {
            scopes: "keyword",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "keyword.control",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "keyword.operator",
            foreground: 0x00_0000,
        },
        Rule {
            scopes: "keyword.operator.new, keyword.operator.expression, keyword.operator.cast, keyword.operator.sizeof, keyword.operator.alignof, keyword.operator.typeid, keyword.operator.alignas, keyword.operator.instanceof, keyword.operator.logical.python, keyword.operator.wordlike",
            foreground: 0x00_00ff,
        },
        Rule {
            scopes: "keyword.other.unit",
            foreground: 0x09_8658,
        },
        Rule {
            scopes: "punctuation.section.embedded.begin.php, punctuation.section.embedded.end.php",
            foreground: 0x80_0000,
        },
        Rule {
            scopes: "support.function.git-rebase",
            foreground: 0x04_51a5,
        },
        Rule {
            scopes: "constant.sha.git-rebase",
            foreground: 0x09_8658,
        },
        Rule {
            scopes: "storage.modifier.import.java, variable.language.wildcard.java, storage.modifier.package.java",
            foreground: 0x00_0000,
        },
        Rule {
            scopes: "variable.language",
            foreground: 0x00_00ff,
        },
    ],
};

/// Dark (Visual Studio)。
pub(super) const DARK: ThemeRules = ThemeRules {
    default_foreground: 0xd4_d4d4,
    rules: &[
        Rule {
            scopes: "meta.embedded, source.groovy.embedded, string meta.image.inline.markdown, variable.legacy.builtin.python",
            foreground: 0xd4_d4d4,
        },
        Rule {
            scopes: "header",
            foreground: 0x00_0080,
        },
        Rule {
            scopes: "comment",
            foreground: 0x6a_9955,
        },
        Rule {
            scopes: "constant.language",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "constant.numeric, variable.other.enummember, keyword.operator.plus.exponent, keyword.operator.minus.exponent",
            foreground: 0xb5_cea8,
        },
        Rule {
            scopes: "constant.regexp",
            foreground: 0x64_6695,
        },
        Rule {
            scopes: "entity.name.tag",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "entity.name.tag.css, entity.name.tag.less",
            foreground: 0xd7_ba7d,
        },
        Rule {
            scopes: "entity.other.attribute-name",
            foreground: 0x9c_dcfe,
        },
        Rule {
            scopes: "entity.other.attribute-name.class.css, source.css entity.other.attribute-name.class, entity.other.attribute-name.id.css, entity.other.attribute-name.parent-selector.css, entity.other.attribute-name.parent.less, source.css entity.other.attribute-name.pseudo-class, entity.other.attribute-name.pseudo-element.css, source.css.less entity.other.attribute-name.id, entity.other.attribute-name.scss",
            foreground: 0xd7_ba7d,
        },
        Rule {
            scopes: "invalid",
            foreground: 0xf4_4747,
        },
        Rule {
            scopes: "markup.bold",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "markup.heading",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "markup.italic",
            foreground: 0xc5_86c0,
        },
        Rule {
            scopes: "markup.inserted",
            foreground: 0xb5_cea8,
        },
        Rule {
            scopes: "markup.deleted",
            foreground: 0xce_9178,
        },
        Rule {
            scopes: "markup.changed",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "punctuation.definition.quote.begin.markdown",
            foreground: 0x6a_9955,
        },
        Rule {
            scopes: "punctuation.definition.list.begin.markdown",
            foreground: 0x67_96e6,
        },
        Rule {
            scopes: "markup.inline.raw",
            foreground: 0xce_9178,
        },
        Rule {
            scopes: "punctuation.definition.tag",
            foreground: 0x80_8080,
        },
        Rule {
            scopes: "meta.preprocessor, entity.name.function.preprocessor",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "meta.preprocessor.string",
            foreground: 0xce_9178,
        },
        Rule {
            scopes: "meta.preprocessor.numeric",
            foreground: 0xb5_cea8,
        },
        Rule {
            scopes: "meta.structure.dictionary.key.python",
            foreground: 0x9c_dcfe,
        },
        Rule {
            scopes: "meta.diff.header",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "storage",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "storage.type",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "storage.modifier, keyword.operator.noexcept",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "string, meta.embedded.assembly",
            foreground: 0xce_9178,
        },
        Rule {
            scopes: "string.tag",
            foreground: 0xce_9178,
        },
        Rule {
            scopes: "string.value",
            foreground: 0xce_9178,
        },
        Rule {
            scopes: "string.regexp",
            foreground: 0xd1_6969,
        },
        Rule {
            scopes: "punctuation.definition.template-expression.begin, punctuation.definition.template-expression.end, punctuation.section.embedded",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "meta.template.expression",
            foreground: 0xd4_d4d4,
        },
        Rule {
            scopes: "support.type.vendored.property-name, support.type.property-name, source.css variable, source.coffee.embedded",
            foreground: 0x9c_dcfe,
        },
        Rule {
            scopes: "keyword",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "keyword.control",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "keyword.operator",
            foreground: 0xd4_d4d4,
        },
        Rule {
            scopes: "keyword.operator.new, keyword.operator.expression, keyword.operator.cast, keyword.operator.sizeof, keyword.operator.alignof, keyword.operator.typeid, keyword.operator.alignas, keyword.operator.instanceof, keyword.operator.logical.python, keyword.operator.wordlike",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "keyword.other.unit",
            foreground: 0xb5_cea8,
        },
        Rule {
            scopes: "punctuation.section.embedded.begin.php, punctuation.section.embedded.end.php",
            foreground: 0x56_9cd6,
        },
        Rule {
            scopes: "support.function.git-rebase",
            foreground: 0x9c_dcfe,
        },
        Rule {
            scopes: "constant.sha.git-rebase",
            foreground: 0xb5_cea8,
        },
        Rule {
            scopes: "storage.modifier.import.java, variable.language.wildcard.java, storage.modifier.package.java",
            foreground: 0xd4_d4d4,
        },
        Rule {
            scopes: "variable.language",
            foreground: 0x56_9cd6,
        },
    ],
};
