# Bloqueos

## 2026-11-06 — no se puede compilar el árbol Java

- Comando no disponible: `mvn` (`No se ha encontrado la orden «mvn»`).
- El tag 10.1.0 no incluye `mvnw`.
- Java 25 sí está: `/usr/lib/jvm/java-25-openjdk-amd64`.
- Efecto: no se ejecutó `mvn clean package` ni la suite JUnit upstream.
- Alternativa usada: el binario publicado `questdb-10.1.0-no-jre-bin.tar.gz`, cuyo `Build-Commit-Hash` es `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.
- No bloquea H1. Bloquea regenerar la referencia compilando el fuente y ejecutar los tests Java upstream.

El servidor Rust ofrece `/health`, HTTP GET de solo lectura, append ILP/TCP limitado y CRUD parcial por PostgreSQL Wire usando solo archivos nativos QuestDB. El contrato SQL principal de `record_demo.sal` tiene una regresión integrada; todavía faltan defaults generales, modos MATCH distintos de SIMPLE/FULL y secuencias completas, el catálogo PostgreSQL general y JSONB/subconsultas generales, así que no se declara compatible con toda Seawater. Los bloqueos de verificación externos abiertos se documentan a continuación. Alcance y límites: `docs/compatibility.md`.

## 2026-12-10 — la referencia viva termina con la invocación de arranque

`tools/run_reference.sh` muestra el banner de QuestDB 10.1.0, pero el proceso ya no está disponible al terminar la llamada a la herramienta; `/exec` en `127.0.0.1:19011` devuelve `connection refused`. Se confirma que `reference/questdb` apunta al commit fijado `e11c837f8a169b533540bd6fa57ef3d520b68ad9`, y la identidad declarada del binario está en `docs/upstream.md`. Impacto: no se pudo contrastar en vivo `PARTITION BY WEEK`; se usó el código upstream fijado y se dejó como límite pendiente la apertura cruzada de una tabla WEEK.

## 2026-12-09 — issues pendientes de alcance mayor

- `IN (SELECT ...)` numérico ya se ejecuta en la ruta PGWire mediante expansión a lista literal; el motor de fixtures, el CLI y HTTP `/exec` conservan deliberadamente el rechazo de QuestDB 10.1.0 para no invalidar las capturas diferenciales.
- `CREATE TABLE AS SELECT` no está implementado; el error lo declara explícitamente.
- Las tablas particionadas (`DAY/MONTH/YEAR/HOUR`) admiten appends en orden pero no O3: una fila con timestamp menor que el máximo publicado se rechaza en lugar de reordenarse. La lectura de esos cuatro esquemas sí se cotejó con tablas reales de QuestDB 10.1.0.
- `PARTITION BY WEEK` se implementó el 2026-12-10 con directorios ISO y appends ordenados; falta cotejar en vivo una tabla WEEK creada por QuestDB y probar apertura cruzada.
- No hay evidencia viva del oráculo para las nuevas cláusulas (`HAVING`, `JOIN` multi-condición, tablas derivadas, `TIMESTAMP(col)`, `DISTINCT`, `UNION`, `EXISTS`, `ANY(ARRAY)`, `INSERT ... SELECT`, `ON CONFLICT`, `RENAME` y `TRUNCATE`); las pruebas son locales del port. Los issues #9–#18 quedan implementados dentro de ese límite, sin declarar paridad completa.
- `DISTINCT` deduplica el resultado final, `UNION` solo cubre la forma binaria de nivel superior, `EXISTS` solo reconoce una igualdad de correlación, `= ANY` no admite parámetros y `ON CONFLICT` solo `DO NOTHING`.
- La expansión numérica de `IN (SELECT ...)` diverge a propósito de QuestDB 10.1.0, que rechaza el cursor; no se declara compatibilidad de ese caso en el motor de fixtures.
