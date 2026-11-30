use slowlog_core::fingerprint::{abstract_label, class_id, fingerprint};

#[test]
fn labels_and_ids_snapshot() {
    let statements = [
        "SELECT * FROM users WHERE id = 7",
        "select a.id from shop.orders a join customers c on c.id = a.customer_id where c.email = 'x@y.z'",
        "INSERT INTO log_5 (a,b) VALUES (1,'x'),(2,'y')",
        "UPDATE stock SET qty = qty - 1 WHERE sku = 'k'",
        "DELETE FROM `sessions` WHERE expires < 100",
        "REPLACE INTO cache (k, v) VALUES ('a', 1)",
        "select 1 from a join b join c join d join e",
        "use shop",
        "COMMIT",
        "SET autocommit=0",
        "select `T1`.x from `T1` where n not in ('a','b') limit 3 offset 4",
        "TRUNCATE TABLE audit.events",
        "select 1 /* c */ from dual -- fin",
    ];
    let lines: Vec<String> = statements
        .iter()
        .map(|sql| {
            let fp = fingerprint(sql);
            format!("{:<20} {}  <-  {}", abstract_label(&fp), class_id(&fp), fp)
        })
        .collect();
    insta::assert_snapshot!(lines.join("\n"));
}
