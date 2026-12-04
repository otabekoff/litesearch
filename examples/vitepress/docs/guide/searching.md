# Searching

## Prefix search

Prefix search finds terms that start with the query, which is what a search
box needs while the user is typing.

## Fuzzy search

Fuzzy search tolerates typos: a query for "levenshtein" also finds
"levenstein". The maximum edit distance is proportional to the term length.

## Boosting

Boost fields, terms or documents to tune the ranking. Results are ranked with
BM25+.
