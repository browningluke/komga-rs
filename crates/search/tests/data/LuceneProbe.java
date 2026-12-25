import com.fasterxml.jackson.databind.ObjectMapper;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import org.apache.lucene.analysis.*;
import org.apache.lucene.analysis.tokenattributes.*;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.queryparser.classic.*;
import org.apache.lucene.search.*;
import org.apache.lucene.store.ByteBuffersDirectory;
import org.gotson.komga.infrastructure.search.*;

/**
 * Records what Lucene does, with the analyzers of Komga, as expected values for the tests.
 * See README.md for how to run it.
 */
public class LuceneProbe {
  static final ObjectMapper JSON = new ObjectMapper();
  static final String[][] FIELDS = {{"title", "isbn"}, {"title"}, {"name"}, {"name"}};
  static final String[] TYPES = {"book", "series", "collection", "readlist"};

  /** Tokens as "term" when the position moves by one, or "term+n" otherwise. */
  static List<String> tokens(Analyzer analyzer, String text) throws IOException {
    List<String> out = new ArrayList<>();
    try (TokenStream ts = analyzer.tokenStream("f", text)) {
      CharTermAttribute term = ts.addAttribute(CharTermAttribute.class);
      PositionIncrementAttribute inc = ts.addAttribute(PositionIncrementAttribute.class);
      ts.reset();
      while (ts.incrementToken()) {
        int i = inc.getPositionIncrement();
        out.add(i == 1 ? term.toString() : term + "+" + i);
      }
      ts.end();
    }
    return out;
  }

  static Query parse(String q, String[] fields) throws Exception {
    MultiFieldQueryParser parser = new MultiFieldQueryParser(fields, new MultiLingualAnalyzer());
    parser.setDefaultOperator(QueryParser.Operator.AND);
    return parser.parse(q + " *:*");
  }

  public static void main(String[] args) throws Exception {
    Path dir = Path.of(args[0]);
    try (PrintWriter w = new PrintWriter(dir.resolve("tokens.jsonl").toFile(), "UTF-8")) {
      Analyzer[] all = {
        new MultiLingualAnalyzer(), new MultiLingualNGramAnalyzer(3, 10, true), new MultiLingualNGramAnalyzer(3, 5, false)
      };
      for (String line : Files.readAllLines(dir.resolve("texts.txt"))) {
        List<Object> row = new ArrayList<>(List.of(line));
        for (Analyzer a : all) row.add(tokens(a, line));
        w.println(JSON.writeValueAsString(row));
      }
    }

    List<String> queries = Files.readAllLines(dir.resolve("queries.txt"));
    try (PrintWriter w = new PrintWriter(dir.resolve("parsed.jsonl").toFile(), "UTF-8")) {
      for (String q : queries) {
        String parsed;
        try {
          parsed = parse(q, FIELDS[0]).toString();
        } catch (Exception e) { // LuceneHelper returns nothing for any error
          parsed = null;
        }
        w.println(JSON.writeValueAsString(Arrays.asList(q, parsed)));
      }
    }

    // the same text fields for all types: only the default fields change
    IndexWriter iw = new IndexWriter(new ByteBuffersDirectory(), new IndexWriterConfig(new MultiLingualNGramAnalyzer(3, 10, true)));
    int id = 0;
    for (String line : Files.readAllLines(dir.resolve("documents.jsonl"))) {
      Map<?, ?> doc = JSON.readValue(line, Map.class);
      Document d = new Document();
      d.add(new StringField("type", (String) doc.get("type"), Field.Store.NO));
      d.add(new StringField("id", "" + id++, Field.Store.YES));
      for (Object f : (List<?>) doc.get("fields"))
        d.add(new TextField((String) ((List<?>) f).get(0), (String) ((List<?>) f).get(1), Field.Store.NO));
      iw.addDocument(d);
    }
    iw.forceMerge(1);
    iw.commit();
    IndexSearcher searcher = new IndexSearcher(DirectoryReader.open(iw));
    try (PrintWriter w = new PrintWriter(dir.resolve("results.jsonl").toFile(), "UTF-8")) {
      for (String q : queries) {
        for (int t = 0; t < TYPES.length; t++) {
          List<Object> hits = new ArrayList<>();
          try {
            Query query = new BooleanQuery.Builder()
              .add(parse(q, FIELDS[t]), BooleanClause.Occur.MUST)
              .add(new TermQuery(new Term("type", TYPES[t])), BooleanClause.Occur.MUST)
              .build();
            for (ScoreDoc s : searcher.search(query, 1000).scoreDocs)
              hits.add(List.of(searcher.storedFields().document(s.doc).get("id"), s.score));
          } catch (Exception e) {
            hits = null;
          }
          w.println(JSON.writeValueAsString(Arrays.asList(q, TYPES[t], hits)));
        }
      }
    }
  }
}
