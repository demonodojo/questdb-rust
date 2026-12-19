use qdb_sql::{execute, render_tsv};
use qdb_types::Error;
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

mod crud;
mod http;
mod ilp;
mod pgwire;

fn main() -> ExitCode {
    match run(env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            if err.message.starts_with("usage:") {
                ExitCode::from(2)
            } else {
                ExitCode::from(1)
            }
        }
    }
}

fn run(args: Vec<String>) -> Result<(), Error> {
    if let [command, flag, path] = args.as_slice() {
        if command == "wal-apply" && flag == "--data-dir" {
            let root = PathBuf::from(path);
            let _lock = qdb_storage::DatabaseLock::exclusive(&root)?;
            crud::recover_server_state(&root)?;
            println!("{}", qdb_storage::apply_wal_database(&root)?);
            return Ok(());
        }
    }
    if args.first().map(String::as_str) == Some("serve") {
        let mut data_dir: Option<PathBuf> = None;
        let mut http_bind = String::from("127.0.0.1:9000");
        let mut ilp_bind: Option<String> = None;
        let mut pg_bind: Option<String> = None;
        let mut index = 1;
        while index < args.len() {
            let flag = args[index].as_str();
            let value = args
                .get(index + 1)
                .ok_or_else(|| Error::new(format!("missing value for {flag}")))?;
            match flag {
                "--data-dir" => data_dir = Some(PathBuf::from(value)),
                "--http-bind" => http_bind.clone_from(value),
                "--ilp-bind" => ilp_bind = Some(value.clone()),
                "--pg-bind" => pg_bind = Some(value.clone()),
                other => return Err(Error::new(format!("unknown argument `{other}`"))),
            }
            index += 2;
        }
        let data_dir = data_dir.ok_or_else(|| Error::new("missing --data-dir"))?;
        {
            let _lock = qdb_storage::DatabaseLock::exclusive(&data_dir)?;
            crud::recover_server_state(&data_dir)?;
            if let Err(error) = qdb_storage::apply_wal_database(&data_dir) {
                eprintln!("WAL recovery: {error}");
            }
        }
        let wal_root = data_dir.clone();
        std::thread::spawn(move || {
            let mut last_error = None;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(250));
                let result =
                    qdb_storage::DatabaseLock::try_exclusive(&wal_root).and_then(|guard| {
                        if let Some(_guard) = guard {
                            qdb_storage::apply_wal_database(&wal_root)?;
                        }
                        Ok(())
                    });
                let error = result.err().map(|e| e.message);
                if error != last_error {
                    if let Some(message) = &error {
                        eprintln!("WAL apply: {message}");
                    }
                    last_error = error;
                }
            }
        });
        if let Some(address) = ilp_bind {
            let listener = ilp::bind(&address)?;
            let ilp_data_dir = data_dir.clone();
            std::thread::spawn(move || ilp::serve(listener, &ilp_data_dir));
        }
        if let Some(address) = pg_bind {
            let listener = pgwire::bind(&address)?;
            let pg_data_dir = data_dir.clone();
            std::thread::spawn(move || pgwire::serve(listener, &pg_data_dir));
        }
        return http::serve(&data_dir, &http_bind);
    }
    if args.first().map(String::as_str) != Some("query") {
        return Err(Error::new(
            "usage: qdb query --data-dir DIR --sql SQL | qdb wal-apply --data-dir DIR | qdb serve --data-dir DIR [--http-bind HOST:PORT] [--ilp-bind HOST:PORT] [--pg-bind HOST:PORT]\n\
             query reads native and private WAL tables; serve provides HTTP /exec, optional ILP/TCP append, and PostgreSQL Wire queries with native CREATE TABLE, multi-row INSERT RETURNING, UPDATE, DELETE and transactions for the supported subset",
        ));
    }
    let mut data_dir: Option<PathBuf> = None;
    let mut sql: Option<String> = None;
    let mut index = 1;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args
            .get(index + 1)
            .ok_or_else(|| Error::new(format!("missing value for {flag}")))?;
        match flag {
            "--data-dir" => data_dir = Some(PathBuf::from(value)),
            "--sql" => sql = Some(value.clone()),
            other => return Err(Error::new(format!("unknown argument `{other}`"))),
        }
        index += 2;
    }
    let data_dir = data_dir.ok_or_else(|| Error::new("missing --data-dir"))?;
    let sql = sql.ok_or_else(|| Error::new("missing --sql"))?;
    let _lock = qdb_storage::DatabaseLock::shared(&data_dir)?;
    let result = execute(&data_dir, &sql)?;
    print!("{}", render_tsv(&result));
    Ok(())
}
