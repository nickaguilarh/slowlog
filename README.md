# slowlog

[Español](README.md) · [English](README.en.md)

Analizador de slow logs de MySQL, MariaDB y Percona Server, equivalente a `pt-query-digest`, con una TUI
interactiva para filtrar, reordenar, hacer zoom en el tiempo y entrar al detalle **sin volver a leer el archivo**.

- Binario único, sin dependencias de runtime. **Nunca se conecta a ninguna base de datos ni a la red** (no hay
  telemetría ni llamadas de red; el único acceso externo posible es el portapapeles del sistema o la secuencia OSC 52
  del terminal al pulsar `y`).
- Lee archivos planos, `.gz` y stdin (`-`). Varios archivos se combinan en un solo análisis.
- Dos modos: **TUI** (por defecto, si hay terminal) y **`--no-tui`** (texto/JSON apto para pipes y CI).

## Plataformas

| Plataforma | Estado |
|---|---|
| **macOS** (Apple Silicon) | Es donde se ha desarrollado, probado y medido todo (TUI en un pty real incluida). |
| **Linux** (x86_64) | La CI (`ubuntu-latest`) pasa formato, clippy y todas las pruebas. No se ha probado a mano. |
| **Windows** (MSVC) | La CI (`windows-latest`) pasa formato, clippy y todas las pruebas. No se ha probado a mano. La variante GNU solo se ha comprobado que compila (`cargo check`), no se ha ejecutado. |

La CI (`.github/workflows/ci.yml`) compila, pasa clippy y ejecuta todas las pruebas en Linux, macOS y Windows, y además
compila todo con Rust 1.88 para garantizar la versión mínima. Requiere Rust **1.88 o superior**.

Diferencias y límites por plataforma:

- **Windows:** los permisos `0600` del JSON exportado solo existen en Unix (en Windows el fichero hereda los permisos de
  su carpeta); la RAM pico no se mide en la prueba de rendimiento; pasar el log por stdin a la **TUI** no está verificado
  (usa `--no-tui` con `-`). Usa Windows Terminal: la consola clásica puede dibujar mal los bloques y flechas (`█ ▼ ▲`).
- **Linux:** el portapapeles necesita un entorno gráfico X11 (o XWayland); sin él, o por SSH, se usa la secuencia OSC 52
  del terminal, que debe tenerla habilitada.
- Las cifras de rendimiento de este documento son de un Mac de 14 núcleos; en otras máquinas variarán.

## Releases

Los binarios para Linux, macOS y Windows (x86_64 y ARM64) se publican en
[Releases](../../releases) con release-please. Cómo se publica una versión: [`docs/RELEASING.md`](docs/RELEASING.md).

## Compilar

```sh
cargo build --release          # binario en target/release/slowlog
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings && cargo fmt --check
```

## Uso

```
slowlog [OPCIONES] ARCHIVO...        # '-' = stdin

  --no-tui                 salida de texto (resumen + profile + detalle) en vez de la TUI
  --order-by ATTR:AGG      Query_time:sum (defecto) | Rows_examined:max | Query_time:p95 | count
                           (agregados: sum avg max min p95 median stddev count vm; añade :asc para
                           de menor a mayor, p. ej. Query_time:vm:asc; vm = varianza/media)
  --limit N                clases a detallar (10)
  --profile-only           solo resumen + profile
  --since FECHA / --until FECHA     ISO (2026-11-27 o 2026-11-27T23:30:00); sin zona = UTC
  --db X (repetible) / --user X (repetible) / --min-time S
  --table T (repetible)    solo clases que usan la tabla T; admite comodín: orders, order_*, *_details
  --min-calls N / --max-calls N    solo clases con entre N y M llamadas (ponderadas, tras el resto de filtros)
  --show-id                muestra el ID hex de cada clase (oculto por defecto)
  --rate-limit N           factor de muestreo si el log no trae Log_slow_rate_limit
  --always-write-time S    (0.5) las entradas igual o más lentas pesan 1
  --no-weights             no escala el muestreo; el aviso dice que los totales NO están escalados
  --max-sql-chars N        trunca el ejemplo en la salida de texto (2000); el EXPLAIN nunca se trunca
  --json RUTA              exporta el resultado (permisos 0600)
  --lang es|en             idioma de la interfaz y los informes (también SLOWLOG_LANG); por defecto, inglés
```

Ejemplos:

```sh
slowlog slow.log.old.gz slow.log.gz                         # TUI con dos archivos
slowlog --no-tui --limit 20 --order-by Rows_examined:max slow.log
slowlog --no-tui --db shop --min-time 0.5 --since 2026-11-27 --json out.json slow.log.gz
ssh db 'cat /var/log/mysql/slow.log' | slowlog --no-tui --profile-only -
```

Códigos de salida: `0` ok, `1` sin entradas tras los filtros, `2` error de uso o de archivo (incluye `.gz`
truncado y la falta de terminal sin `--no-tui`), `130` Ctrl-C.

Los filtros por tabla y por llamadas son **de clase**: se evalúan sobre lo que queda tras los demás filtros (por ejemplo, `--min-calls 100 --db shop` cuenta las llamadas dentro de `shop`) y los totales, el Resumen y la línea de tiempo se recalculan solo con las clases que pasan. La tabla se compara con el nombre exacto (sin distinguir mayúsculas, con o sin `db.`), no por subcadena; usa `*` para patrones.

En `--no-tui` los filtros (`--db`, `--user`, `--since`, `--until`, `--min-time`) se aplican **al leer**: lo que no
pasa el filtro no se guarda y la consulta de ejemplo de cada clase es la más lenta entre las entradas aceptadas.
En la TUI se carga todo el log y los filtros se aplican dinámicamente sobre las columnas en memoria.

## Idioma (español / inglés)

Toda la interfaz (TUI, informes de texto, hallazgos, avisos, errores y `--help`) está completa en **inglés** (por
defecto) y en **español**, sin mezclar idiomas. Se elige de tres formas, de mayor a menor prioridad:

1. `--lang es` o `--lang en` al ejecutar.
2. La variable de entorno `SLOWLOG_LANG=es` (para tener español siempre, ponla en tu `~/.zshrc`:
   `export SLOWLOG_LANG=es`). Acepta también `es_PE.UTF-8`, `en_US`, etc.; un valor desconocido da inglés.
3. Dentro de la TUI, la tecla **`L`** cambia de idioma al instante, sin recargar el log.

```sh
slowlog --lang es $D/slow.log.old.gz $D/slow.log.gz
SLOWLOG_LANG=es slowlog --no-tui --profile-only $D/slow.log.gz
```

Los nombres de atributos de MySQL (`Query_time`, `Rows_examined`…) y el SQL no se traducen. Los mensajes propios de
`clap` ante argumentos inválidos (`error: invalid value …`) salen en inglés en ambos idiomas.

## Abrir ambos logs a la vez

Pasa los dos archivos en la misma orden; se combinan en **un solo análisis** (las clases, tiempos y la línea de tiempo
suman los dos). Pueden ser `.gz` o planos y se leen en paralelo entre sí:

```sh
D=/var/log/mysql   # or wherever your slow logs are
slowlog $D/slow.log.old.gz $D/slow.log.gz            # TUI con los dos
slowlog --no-tui $D/slow.log.old.gz $D/slow.log.gz   # el mismo análisis en texto
slowlog $D/*.gz                                       # todos los .gz de la carpeta
```

El Resumen muestra los archivos cargados en la línea `Archivos:`. Si quieres ver cada log por separado, abre dos
terminales, una por archivo. Si el segundo log empieza donde acaba el primero, la línea de tiempo los muestra seguidos.

## Las vistas en detalle

`Tab` / `Shift+Tab` recorren las cinco vistas; la barra de arriba marca la activa y, a la derecha, si los pesos del
muestreo están `ON ×N` (totales estimados) u `OFF (crudo)`. Debajo, la barra de filtros muestra los filtros activos,
el orden, el zoom, la búsqueda y cuánto tardó el último refresco en milisegundos.

### 1. Resumen

El estado general del log (con los filtros y el zoom actuales):

- **Consultas** totales (estimadas si el log está muestreado, con las «registradas» entre paréntesis) y **clases únicas**.
- **QPS** (consultas por segundo) y **Concurrencia** (tiempo total de consultas dividido entre la duración: 3,0x
  significa que de media había 3 consultas ejecutándose a la vez).
- **Rango** de fechas (UTC) y **Archivos** cargados.
- El **aviso de muestreo** en amarillo cuando el log trae `Log_slow_rate_limit`.
- Una tabla con **todos los atributos**: `total`, `mín`, `máx`, `prom`, `95%`, `desv` y `mediana` de `Query_time`,
  `Lock_time`, `Rows_sent`, `Rows_examined`, `InnoDB_*`, etc. `↑↓` desplaza cuando hay más filas de las que caben.

Los estadísticos globales se calculan en segundo plano: si aplicas un filtro sale «Calculando…» unos milisegundos.
Úsala para orientarte: ¿cuánto tiempo abarca?, ¿hay muestreo?, ¿el `max` está muy por encima del `95%`?

### 2. Profile (la vista principal)

Una fila por clase de consulta (la misma consulta con los literales cambiados por `?`), ordenada por el criterio
activo (por defecto, tiempo total). Columnas:

| Columna | Qué es |
|---|---|
| Pos | Posición según el orden activo |
| ID | Identificador de la clase (`0x` + 16 hex del MD5 del fingerprint, como `pt-query-digest`). **Oculto por defecto**: `i` lo muestra (a 80 columnas, abreviado) y lo vuelve a ocultar |
| Respuesta | Tiempo total acumulado por la clase |
| % carga | Parte del tiempo total, con barra: amarillo ≥ 10 %, rojo ≥ 25 % |
| Llamadas | Ejecuciones (estimadas si hay muestreo) |
| T/llam | Tiempo medio por ejecución (amarillo ≥ 1 s, rojo ≥ 10 s) |
| V/M | Varianza entre media del tiempo. `!` ≥ 1 (errático), `!!` ≥ 10 (muy errático) |
| Item | Etiqueta (verbo y hasta 3 tablas, como `pt-query-digest`) seguida de los **rasgos** que distinguen la consulta: `SELECT orders order_details · select * · 1 join · where customer_id, status · order created_at desc · limit`. Dos clases con la misma etiqueta se diferencian por sus rasgos (columnas del `WHERE`, `GROUP BY`, `ORDER BY`, joins, `LIMIT`…). A menos de 100 columnas se omite la columna ID y el resumen del `select` para dar sitio |

Con altura suficiente, un **panel inferior** muestra el fingerprint completo (la consulta con `?` en lugar de los literales) de la fila seleccionada, con su ID. La última fila, `MISC`, agrupa el resto de clases. Mueve el cursor con `↑↓`/`j k`, `PgUp/PgDn`, `g/G`; `Enter` abre el
detalle. Con `/` buscas texto en el fingerprint, la etiqueta y el SQL de ejemplo (las coincidencias se marcan en
amarillo; `n`/`N` saltan entre ellas). `o` y `1`–`5` cambian el orden, `f` filtra.

Cómo leerla: arriba suelen estar (a) clases con **muchas llamadas** de coste medio (el volumen es el problema: caché,
N+1, índices) y (b) clases con **pocas llamadas muy lentas y erráticas** (V/M alto: consultas ocasionales pesadas,
bloqueos o planes malos). Ordena por `count` (`3`) para ver las más frecuentes, por `Query_time:p95` (`2`) para las
lentas «en el peor caso» y por `Rows_examined:max` (`4`) para las que leen más filas.

### 3. Detalle de clase

`Enter` sobre una fila del Profile. Todo lo que hay que saber de esa clase, de arriba abajo:

1. **Cabecera:** etiqueta, ID, `Cantidad` (con `[N registradas]` si hay muestreo), tiempo y su **% de la carga**, rango de
   fechas, QPS y concurrencia de la clase, y el **fingerprint** completo con sus rasgos.
2. **Tabla de atributos** con `total/mín/máx/prom/95%/desv/mediana` de cada métrica; las celdas atípicas se resaltan
   (ver más abajo).
3. **Usuarios, hosts y bases** más frecuentes (top 5).
4. **Latencia:** histograma ponderado con cubos de 1µs a 10s+; las ejecuciones de 1 s o más salen en amarillo y las
   de 10 s o más en rojo, con `<- lento`.
5. **Hallazgos** en amarillo, con los números reales: índice faltante (filas examinadas por fila devuelta), espera de
   locks, tiempo errático, lecturas de disco altas, full scan / join sin índice / tabla temporal / filesort con
   «x de y ejecuciones».
6. **Ejecución más lenta** con el SQL resaltado (palabras clave, cadenas, números y comentarios). Con filtros activos
   avisa si es aproximada o si su SQL no se conservó (se guardan las 3 más lentas por clase).
7. **Bloque `USE <db>; EXPLAIN <sql>;`** listo para pegar. **`y` lo copia** al portapapeles (con respaldo OSC 52 por SSH) y
   **`Enter` copia todo el detalle** (los puntos 1 a 7) como texto plano, sin truncar el SQL. El EXPLAIN nunca se trunca.

`↑↓`/`PgUp/PgDn` desplazan; `←→` (o `h`/`l`) pasan a la clase anterior o siguiente sin volver al Profile; `Esc` vuelve.

### 4. Tiempo (línea de tiempo)

Gráfico de barras de la carga por intervalo (tiempo total o llamadas, `t` alterna). Eje con la hora inicial y final,
y bajo el gráfico la lectura del intervalo bajo el cursor. Con `[` `]` (o `←→`; `{` `}` saltan 10) mueves el cursor;
`m` marca el inicio de un rango (se pinta en amarillo); **`z` hace zoom** a ese rango (o al intervalo del cursor) y el
Profile, el Resumen y los gráficos se recalculan solo para ese rango; `Z` quita el zoom. Sirve para preguntar «¿qué
pasó a las 14:30?»: marca el pico, `z`, vuelve al Profile con `Tab` y mira qué clases lo causaron.

### 5. Comparar

La línea de tiempo del **total** (arriba) frente a la de la **clase seleccionada** (abajo), con la misma escala de
tiempo y un cursor común. Bajo los gráficos aparece cuánto del tiempo del intervalo es de esa clase («x % del tiempo»).
Con `↑↓` cambias de clase sin salir. Úsala para comprobar si una clase explica un pico (sus barras coinciden con las
del total) o es independiente de él.

### Ventanas emergentes

`o` orden (atributo y agregado), `f` filtros (base, usuario, host, flag, tabla, tiempo mínimo, llamadas mínimas/máximas, fechas), `?` ayuda, `e`
exportar (aviso de que el JSON tiene SQL real). Todas se cierran con `Esc`.

## Qué se resalta

Para que lo importante salte a la vista (amarillo = atípico, rojo = grave; **sin color** se usa negrita, subrayado y
los marcadores `!`/`!!`):

- **% de carga** de una clase (≥ 10 % amarillo, ≥ 25 % rojo), **R/Call** (≥ 1 s, ≥ 10 s) y **V/M** (≥ 1, ≥ 10).
- En las tablas de atributos (Resumen y Detalle): **máx ≥ 10× el 95 %** (picos aislados; ≥ 100× es grave),
  **desviación ≥ la media** (comportamiento errático; ≥ 3× grave), **Rows_examined** medio ≥ 1 000 con ≥ 20 filas
  examinadas por fila devuelta (≥ 100 grave), **locks** (`Lock_time`, `InnoDB_rec_lock_wait`) ≥ 20 % del tiempo (≥ 50 %
  grave), **InnoDB_IO_r_ops** medio ≥ 1 000 (≥ 10 000 grave), tablas temporales en disco y `Merge_passes` > 0.
  Si hay alguna celda resaltada, una línea gris lo indica bajo la tabla.
- **Histograma:** ejecuciones de 1 s o más en amarillo, de 10 s o más en rojo.
- **Hallazgos** y avisos de muestreo en amarillo; coincidencias de la búsqueda en amarillo.

## Teclas de la TUI

| Tecla | Acción |
|---|---|
| `Tab` / `Shift+Tab` | Cambiar de vista: Resumen · Profile · Detalle · Tiempo · Comparar |
| `↑↓` / `j k`, `PgUp/PgDn`, `g/G` | Mover cursor o desplazar |
| `Enter` | En el Profile, abre el detalle de la clase bajo el cursor (en el Detalle, copia el EXPLAIN; `←→` cambian de clase) |
| `Esc` / `q` | Cerrar ventana, volver al Profile o salir (en el Profile) |
| `o` | Menú de orden: atributo y agregado (`←→` cambia de columna, `Enter` aplica) |
| Clic en un encabezado | En el Profile, ordena por esa columna (`Respuesta`, `Llamadas`, `T/llam`, `V/M`; `% carga` ordena como `Respuesta`): ▼ de mayor a menor, y al pulsarla otra vez ▲ de menor a mayor. También: clic en una fila la selecciona y la rueda desplaza |
| `<` / `>` / `r` | Teclado equivalente: columna ordenable anterior / siguiente, e invertir el sentido |
| `1`–`5` | Atajos: `Query_time:sum`, `Query_time:p95`, `count`, `Rows_examined:max`, `Lock_time:sum` |
| `f` | Filtros: base, usuario, host, **tabla** (escribe para filtrar la lista, `Enter` marca/desmarca), flag en `Yes` (`Full_scan`…), tiempo mínimo, **llamadas mínimas / máximas**, desde, hasta |
| `F` | Quitar todos los filtros (se muestran siempre en la barra superior) |
| `i` | Mostrar / ocultar el ID hex de las clases (columna del Profile, título del panel y Detalle); oculto por defecto |
| `/`, `n`, `N` | Buscar en fingerprint, etiqueta y SQL de ejemplo (sin distinguir mayúsculas); siguiente/anterior |
| `w` | Activar/desactivar los pesos de muestreo; el estado activo siempre se ve arriba a la derecha |
| `[` `]` / `←→`, `{` `}` | Mover el cursor de la línea de tiempo (×10 con llaves) |
| `m` | Marcar el inicio de un rango en la línea de tiempo |
| `z` / `Z` | Zoom al rango marcado (o al intervalo del cursor) / quitar el zoom; el perfil se recalcula |
| `t` | Línea de tiempo por tiempo total o por llamadas |
| `Enter` (en el Detalle) | **Copiar todo el detalle** como texto (cabecera, fingerprint, atributos, usuarios/hosts/bases, histograma, hallazgos, ejemplo y EXPLAIN) |
| `y` | Copiar solo `USE <db>; EXPLAIN <sql>;` de la clase (portapapeles, con respaldo OSC 52); funciona en el Detalle y en el Profile |
| `e` | Exportar JSON del estado actual (filtros y orden incluidos), permisos 0600, con aviso |
| `?` | Ayuda con todas las teclas |
| `L` | Cambiar el idioma (español / inglés) |
| `Ctrl-C` | Salir (código 130) |

El ratón está activo en la TUI (para pulsar encabezados): para seleccionar texto con el ratón mantén **Mayús** (en iTerm2 y Terminal.app de macOS, **Opción**); lo habitual es copiar con `y` o `Enter` en el Detalle.

Colores con significado: rojo = mayor % de carga, amarillo = hallazgos y avisos. Con `NO_COLOR` definido no se usa
ningún color (los estados se distinguen por negrita, subrayado y vídeo inverso). Es usable desde 80×24 y se adapta
al redimensionar; la terminal se restaura siempre al salir, también ante un `panic` o Ctrl-C.

## Formato soportado

MySQL 5.7/8.x, MariaDB y Percona Server (`log_slow_verbosity=full`), con hora en ISO (`2026-11-27T23:33:55.015659Z`)
o en el formato viejo (`240501 10:00:00`); `use db;` antes o después de `SET timestamp`; consultas multilínea;
líneas `\r\n`; UTF-8 con reemplazo de bytes inválidos; preámbulo (`.../mysqld, Version:`, `Tcp port:`,
`Time Id Command Argument`, `DELIMITER`) ignorado. Un `.gz` truncado da un error claro, nunca un `panic`.

Las cabeceras `Nombre: número` son métricas, salvo los identificadores `Thread_id`, `Id`, `Log_slow_rate_limit`,
`Last_errno`, `Killed` e `InnoDB_trx_id`. Los `Nombre: Yes|No` son flags y solo se cuentan los `Yes`.

## Muestreo (`Log_slow_rate_limit`)

Si la entrada declara `Log_slow_rate_limit: N` (N > 1) o se pasa `--rate-limit N`, las entradas con
`Query_time` menor que `--always-write-time` pesan N y las demás 1. El peso se aplica a **todo**: conteos, sumas,
promedio, percentiles, desviación, histograma, usuarios, hosts, bases, flags, QPS y concurrencia. Siempre se muestra
el aviso «Log muestreado (rate limit N): …» y, en el detalle, `Cantidad 209,386 [35,992 registradas]`.

## Diferencias con `pt-query-digest`

- **Percentiles exactos**: `pt-query-digest` los aproxima con histogramas de cubos; aquí son el valor real que
  cumple «primer valor cuyo peso acumulado ≥ ceil(fracción × peso_total)». Lo mismo vale para mediana, desviación y V/M.
- **Ponderación del muestreo automática**: lee `Log_slow_rate_limit` de la propia entrada y escala todo sin que haya
  que pedirlo (`--no-weights` la desactiva).
- **Análisis dinámico**: cada filtro, zoom u orden reagrega columnas en memoria en milisegundos; no se relee el archivo.
- **Hallazgos en lenguaje claro** por clase (índice faltante, esperas de locks, tiempo errático, lecturas de disco,
  full scan / tablas temporales / filesort) y un bloque `USE <db>; EXPLAIN <sql>;` listo para pegar.
- No implementa `--review`/`--history` (tablas en base de datos), `--processlist` ni los formatos `binlog`/`tcpdump`.

## Rendimiento medido

Log real de producción (no está en el repo): `slow.log.old.gz` (227 MB) + `slow.log.gz` (40 MB), 864 720 entradas
registradas (15,3 millones de consultas estimadas con el muestreo), 2 113 clases, Apple Silicon de 14 núcleos.

| | Versión Python de referencia | `slowlog` |
|---|---|---|
| Lectura + análisis (`--no-tui`) | 132 s | 1,0 s |
| RAM pico | 3,1 GB | 221–232 MB (TUI: 226 MB) |
| Lectura sola (criterion, 10 muestras) | – | ≈930 ms |
| Solo descomprimir `slow.log.old.gz` con `gzip -dc` | – | 0,93 s |
| Refrescar un filtro/orden en la TUI | – | 1–5 ms (filtro + agregación + orden: 1,3 ms) |
| Estadísticos globales del Resumen (16 atributos) | – | 59 ms, en segundo plano (no bloquean el refresco) |

El tiempo de lectura está acotado por descomprimir el `.gz` grande (un `.gz` no se puede descomprimir en paralelo): solo
`gzip -dc` ya tarda 0,93 s, casi lo mismo que todo el análisis. Las columnas ocupan 74 MB (eran 138 MB con `f64`).

El tamaño de bloque por defecto es de **1 MB**: con bloques de 8 MB el pico de RAM era de 747 MB con el mismo tiempo de
lectura (cada hilo conserva su memoria de trabajo, que crece con el bloque).

## Diferencias conocidas con la versión Python

Comparadas sobre el log real, el total (15 308 957), las clases únicas (2 113) y los conteos coinciden. Diferencias:

- **Comentarios en el fingerprint**: Python los quitaba por tramos entre literales, de modo que un comentario con
  números o comillas dejaba restos y partía una clase en varias. Aquí se quitan en una sola pasada, fuera de cadenas
  e identificadores. En el log real afecta a 80 clases (633 ejecuciones) que Python agrupa distinto; para las 80, el
  fingerprint de Python sobre el mismo SQL cae en una de las clases «solo Python».
- `# Schema:` vacío: Python guardaba la siguiente clave (`Last_errno:`) como base de datos.
- Etiqueta de `TRUNCATE TABLE x`: aquí `TRUNCATE x` (Python daba `TRUNCATE table`).
- Desviación con varianza ≈ 0: Python deja ruido de punto flotante (p. ej. 9e-10) donde aquí sale 0 exacto.
- Las horas se guardan en segundos enteros (`u32`); la fracción de `# Time:` sin `SET timestamp` se trunca.
- Se conservan las 3 ejecuciones más lentas de cada clase (el SQL del resto se descarta al leer). En la TUI, con
  filtros, el ejemplo es la más lenta de la selección si su SQL se conservó; si no, el detalle lo dice y muestra el
  fingerprint en vez de un ejemplo que no corresponde. En `--no-tui` los filtros se aplican al leer, como en Python.
- El resultado es determinista: clases en orden por ID y filas en el orden del log, así que dos ejecuciones dan
  exactamente el mismo JSON, sin importar el tamaño de bloque ni el reparto entre hilos.
- La interfaz y los informes existen en inglés (por defecto) y español (`--lang`, `SLOWLOG_LANG`, tecla `L`); la versión Python solo estaba en inglés.
- Las columnas son `u32` (enteros) o `u32` en microsegundos exactos, y pasan a `f64` solo si un valor no cabe; se
  leen idénticas a lo parseado. No se usa `f32`: no cumpliría la tolerancia de 1e-9 de la prueba de equivalencia.

## Arquitectura

Workspace con dos crates:

- `slowlog-core` (biblioteca, sin dependencia de la TUI): `parser`, `fingerprint`, `store` (almacén columnar),
  `reader` (streaming + parseo paralelo), `stats`, `analysis` (filtros, pesos, agregación, orden, detalle, línea
  de tiempo, hallazgos), `report` (texto) y `export` (JSON 0600). `synth` genera logs sintéticos deterministas.
- `slowlog` (binario): CLI (`clap`), modo texto y TUI (`ratatui` + `crossterm`).

La lectura usa un hilo por archivo (un `.gz` no se paraleliza al descomprimir, pero varios archivos sí van en
paralelo entre sí), trocea el flujo en bloques cortados en el límite de una entrada (`# Time:`) y parsea los bloques
en paralelo con `rayon`. No se guarda cada evento como objeto: el almacén son vectores paralelos por fila
(clase, hora, usuario/host/base internados, máscara de flags, `Log_slow_rate_limit` y una columna `f64` por
métrica). Por clase solo se conserva el fingerprint, la etiqueta y la ejecución más lenta.

## Seguridad

Los slow logs y los exports contienen consultas con datos reales. El programa no los imprime en logs de depuración;
el JSON exportado se crea con permisos 0600 y la TUI avisa de que el SQL de ejemplo contiene literales reales. Los
fixtures de las pruebas son sintéticos (`crates/slowlog-core/tests/fixtures`, generador en `slowlog_core::synth`).

## Pruebas y benchmark

```sh
cargo test --workspace                                   # parser, fingerprint, estadísticas, formato, TUI (TestBackend + insta)
SLOWLOG_PY_REF=/ruta/a/database/slowlog cargo test -p slowlog --test equivalence -- --nocapture
# prueba de rendimiento con presupuestos (lectura < 20 s, RAM < 400 MB, refresco < 100 ms); solo en release
cargo test --release -p slowlog --test performance -- --nocapture
SLOWLOG_PERF_FILES=/ruta/a.log.gz:/ruta/b.log.gz cargo test --release -p slowlog --test performance -- --nocapture
SLOWLOG_BENCH_FILES=/ruta/a.log.gz:/ruta/b.log.gz cargo bench -p slowlog-core   # sin la variable, usa un log sintético
/usr/bin/time -l target/release/slowlog --no-tui --profile-only a.log.gz b.log.gz > /dev/null   # tiempo y RSS (macOS)
```

La prueba de equivalencia genera logs sintéticos de 50 mil entradas, ejecuta la versión Python de referencia y esta, y
compara IDs de clase, conteos, sumas y percentiles con tolerancia relativa de 1e-9. Se omite (avisando) si no se
define `SLOWLOG_PY_REF`.
