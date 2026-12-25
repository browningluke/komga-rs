# Expected values from Lucene

The tests compare the port with the real Lucene classes and the analyzers of Komga. `LuceneProbe.java` reads the inputs, and writes the expected values.

| Input | Expected values |
|---|---|
| `texts.txt` | `tokens.jsonl`: tokens for a search, and for the index with `3-10` and `3-5` n-grams |
| `queries.txt` | `parsed.jsonl`: the parsed query, or null if it is not valid |
| `documents.jsonl`, `queries.txt` | `results.jsonl`: ids and scores for each type, or null if there is an error |

To run it again, extract `application.jar` and `lib` from `/app` in the image of the original server, extract the jar itself to get the classes, then:

```
javac -cp "BOOT-INF/classes:lib/*" -d out LuceneProbe.java
java -cp "out:BOOT-INF/classes:lib/*" LuceneProbe .
```

The path of the classes is the directory which contains `org/gotson/komga`. All of this runs in Docker, with the image `eclipse-temurin:21-jdk`.
