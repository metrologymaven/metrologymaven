# AQDEF subset 1

Metrology Maven is not Q-DAS certified. This profile uses UTF-8 combined DFQ files with indexed K-lines. Decimal lengths are local limits.

[ZEISS describes QDAS support](https://www.zeiss.com/metrology/us/software/zeiss-piweb.html). [Users report importing DFQ files](https://qualityforum.zeiss.com/topic/18652-can-piweb-planner-or-auto-importer-edit-dfq-files-before-importing/). PiWeb import not verified by the vendor. If references are missing, use a format plugin for PiWeb.

| Field | Meaning | Level | Type | Limit | Mapping | Profiles |
|---|---|---|---|---|---|---|
| [K0001](https://www.aqdef.com/value-fields-k00xx/) | Reading as authored decimal text | value | decimal | 64 | actual | default, piweb |
| [K0009](https://www.aqdef.com/value-fields-k00xx/) | Reading note with evidence basis and status | value | text | 255 | comment | default, piweb |
| [K0100](https://www.prolinksoftware.com/support_article.aspx?id=202) | Number of distinct characteristics in this file | part | int | 10 | count | default, piweb |
| [K1001](https://www.aqdef.com/part-fields-k1xxx/) | Identifier of the inspected part | part | text | 30 | part_id | default, piweb |
| [K1002](https://www.aqdef.com/part-fields-k1xxx/) | Display name for this part | part | text | 80 | part_name | default |
| [K1900](https://www.aqdef.com/part-fields-k1xxx/) | Part note, with a local source_software= prefix for provenance | part | text | 255 | source_software | default, piweb |
| [K2001](https://www.aqdef.com/characteristics-fields-k2xxx-and-k8xxx/) | Identifier for matching this characteristic | char | text | 40 | characteristic_id | default, piweb |
| [K2002](https://www.aqdef.com/characteristics-fields-k2xxx-and-k8xxx/) | Readable label for this characteristic | char | text | 80 | characteristic_name | default, piweb |
| [K2101](https://www.aqdef.com/characteristics-fields-k2xxx-and-k8xxx/) | Authored design target | char | decimal | 64 | nominal | default, piweb |
| [K2110](https://www.aqdef.com/characteristics-fields-k2xxx-and-k8xxx/) | Minimum permitted by the specification | char | decimal | 64 | lower_limit | default, piweb |
| [K2111](https://www.aqdef.com/characteristics-fields-k2xxx-and-k8xxx/) | Maximum permitted by the specification | char | decimal | 64 | upper_limit | default, piweb |
| [K2142](https://www.aqdef.com/characteristics-fields-k2xxx-and-k8xxx/) | Unit label used with readings | char | text | 80 | unit | default, piweb |
