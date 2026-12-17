# M23-T3 · Rendimiento offline

Base f7e63ac y motor del candidato c387fbed. La medición final se hizo sobre el código integrado en 0eab4f1. La única diferencia posterior hasta c387fbed afecta a las rutas del empaquetador xtask. Windows x64, misma máquina, mismo código m23_bench.rs y compilador del workspace. Cargo test --no-run para el perfil de pruebas y --release para optimizado. Se copió solo el test a un archivo extraído del commit base. scripts/bench-v3.py invoca ambos ejecutables alternando el orden entre series. Cada escenario incluye calentamiento y diez repeticiones por versión y serie. Las cifras de memoria e I/O cubren el proceso de prueba, incluido el calentamiento. Los tiempos no representan latencia de un proveedor real.

Se comprueban 20 agentes por escenario de concurrencia, 16 para cancelación y cero para replay. El replay reconstruye 4096 lecturas del journal, rechaza accesos en vivo y verifica sus valores. El tiempo de cancelación incluye la salida del motor y la limpieza tras stop.

## Investigación

En el perfil de prueba se superó el umbral del 15 % en p95 de cancelación y en release se repitió en p50. La revisión localizó asignaciones del canal de steering para backends sin esa capacidad y creación de cadenas de estado en la ruta de control. El candidato elimina las primeras y aplaza las segundas hasta construir la respuesta pública. Se añadió plain_backend_without_steer_calls_run_directly, que fallaba antes del cambio. La segunda medición optimizada sigue superando el umbral de cancelación. El coste absoluto adicional de la mediana es inferior a 0,1 ms, pero no se ha aislado una causa única. No se suprimieron los controles por generación ni el drenado de eventos.

Resultado de scripts/bench-v3.py en las tres comparativas, código 1. Se requiere perfilado del cierre de los 16 agentes y de la VM antes de recomendar producción. Ninguna serie perdió eventos terminales.

## Candidato final optimizado

~~~text
M23-T3 benchmark report (offline FakeBackend; 1 warmup + 10 repetitions per series)
Times in ms; memory in MiB; I/O in KiB. Process peak memory and I/O cover warmup plus measured runs.
Dispersion = (max - min) / p50 * 100. Cancellation cases report stop-to-terminal latency as p50/p95.
Terminal columns are expected/observed/losses summed or constant per run.
Process sampling mode(s): windows-ctypes

=== Series 1 ===
case             role            p50       p95       min       max   disp%    memMiB     ioRKiB     ioWKiB    term(e/o/l)
concurrency-1    base        320.483   329.395   310.208   329.731    6.09      7.86        2.0        0.5        20/20/0
concurrency-1    candidate   315.539   336.038   309.144   341.023   10.10      8.04        2.0        0.5        20/20/0
concurrency-6    base         63.254    72.454    60.682    78.919   28.83      7.97        0.0        0.5        20/20/0
concurrency-6    candidate    62.173    70.071    61.146    72.005   17.47      8.07        0.0        0.5        20/20/0
concurrency-16   base         30.857    31.516    29.656    31.698    6.62      7.93        0.0        0.5        20/20/0
concurrency-16   candidate    30.964    31.948    30.102    32.312    7.14      8.23        0.0        0.5        20/20/0
cancel-16        base          0.231     0.267     0.211     0.281   30.32      7.76        0.0        0.5        16/16/0
cancel-16        candidate     0.286     0.303     0.271     0.309   13.29      8.09        0.0        0.5        16/16/0
replay-4096      base         30.923    31.398    28.989    31.409    7.82     16.89        0.0        0.5          0/0/0
replay-4096      candidate    30.320    31.493    29.628    31.720    6.90     17.09        0.0        0.5          0/0/0

--- Series 1: candidate vs base (positive delta = candidate slower) ---
case              p50 delta%  p95 delta%           status
concurrency-1          -1.54        2.02               ok
concurrency-6          -1.71       -3.29               ok
concurrency-16          0.34        1.37               ok
cancel-16              23.54       13.26          p50>15%
replay-4096            -1.95        0.30               ok

=== Series 2 ===
case             role            p50       p95       min       max   disp%    memMiB     ioRKiB     ioWKiB    term(e/o/l)
concurrency-1    base        316.042   344.740   311.086   359.582   15.35      7.85        0.0        0.5        20/20/0
concurrency-1    candidate   321.049   344.173   309.724   347.173   11.66      8.15        0.0        0.5        20/20/0
concurrency-6    base         62.357    63.683    61.092    63.982    4.63      7.97        0.0        0.5        20/20/0
concurrency-6    candidate    61.986    72.107    54.974    77.602   36.51      8.11        0.0        0.5        20/20/0
concurrency-16   base         31.220    31.596    30.500    31.688    3.80      7.93        0.0        0.5        20/20/0
concurrency-16   candidate    31.406    32.121    30.539    32.398    5.92      8.22        0.0        0.5        20/20/0
cancel-16        base          0.227     0.246     0.215     0.252   16.55      7.84        0.0        0.5        16/16/0
cancel-16        candidate     0.312     0.340     0.293     0.343   16.30      8.10        0.0        0.5        16/16/0
replay-4096      base         28.477    29.349    27.221    29.445    7.81     16.84        0.0        0.5          0/0/0
replay-4096      candidate    30.427    31.215    29.314    31.321    6.60     17.06        0.0        0.5          0/0/0

--- Series 2: candidate vs base (positive delta = candidate slower) ---
case              p50 delta%  p95 delta%           status
concurrency-1           1.58       -0.16               ok
concurrency-6          -0.59       13.23               ok
concurrency-16          0.60        1.66               ok
cancel-16              37.22       38.38 p50>15%, p95>15%
replay-4096             6.85        6.36               ok

=== Summary ===
Terminal event losses (all runs): 0
Repeated candidate regression >15% in both series: cancel-16 (p50)
Action: investigate the repeated regressions before accepting.
~~~

## Optimizado antes de ajustar el canal

~~~text
M23-T3 benchmark report (offline FakeBackend; 1 warmup + 10 repetitions per series)
Times in ms; memory in MiB; I/O in KiB. Process peak memory and I/O cover warmup plus measured runs.
Dispersion = (max - min) / p50 * 100. Cancellation cases report stop-to-terminal latency as p50/p95.
Terminal columns are expected/observed/losses summed or constant per run.
Process sampling mode(s): windows-ctypes

=== Series 1 ===
case             role            p50       p95       min       max   disp%    memMiB     ioRKiB     ioWKiB    term(e/o/l)
concurrency-1    base        326.058   347.317   311.055   356.712   14.00      7.84        2.0        0.5        20/20/0
concurrency-1    candidate   326.568   342.657   308.209   343.671   10.86      8.15        1.9        0.5        20/20/0
concurrency-6    base         62.680    71.032    62.239    77.036   23.61      7.98        0.0        0.5        20/20/0
concurrency-6    candidate    62.330    63.928    60.329    64.212    6.23      8.11        0.0        0.5        20/20/0
concurrency-16   base         30.814    32.469    30.052    32.763    8.80      7.93        0.0        0.5        20/20/0
concurrency-16   candidate    31.165    31.646    30.360    31.714    4.35      8.23        0.0        0.5        20/20/0
cancel-16        base          0.255     0.319     0.240     0.351   43.36      7.71        0.0        0.5        16/16/0
cancel-16        candidate     0.302     0.337     0.287     0.342   17.94      8.07        0.0        0.5        16/16/0
replay-4096      base         29.679    30.264    28.269    30.366    7.06     16.89        0.0        0.5          0/0/0
replay-4096      candidate    30.872    31.821    29.701    31.930    7.22     17.05        0.0        0.5          0/0/0

--- Series 1: candidate vs base (positive delta = candidate slower) ---
case              p50 delta%  p95 delta%           status
concurrency-1           0.16       -1.34               ok
concurrency-6          -0.56      -10.00               ok
concurrency-16          1.14       -2.53               ok
cancel-16              18.70        5.49          p50>15%
replay-4096             4.02        5.15               ok

=== Series 2 ===
case             role            p50       p95       min       max   disp%    memMiB     ioRKiB     ioWKiB    term(e/o/l)
concurrency-1    base        324.300   340.596   311.418   345.833   10.61      7.79        0.0        0.5        20/20/0
concurrency-1    candidate   327.814   338.406   308.352   344.190   10.93      8.07        0.0        0.5        20/20/0
concurrency-6    base         62.695    74.268    58.268    82.877   39.25      7.88        0.0        0.5        20/20/0
concurrency-6    candidate    62.344    72.503    60.708    79.639   30.36      8.12        0.0        0.5        20/20/0
concurrency-16   base         31.285    31.776    30.662    31.989    4.24      7.85        0.0        0.5        20/20/0
concurrency-16   candidate    31.415    31.959    30.705    32.168    4.66      8.14        0.0        0.5        20/20/0
cancel-16        base          0.217     0.344     0.197     0.409   97.47      7.85        0.0        0.5        16/16/0
cancel-16        candidate     0.298     0.315     0.284     0.316   10.49      8.08        0.0        0.5        16/16/0
replay-4096      base         28.826    29.522    27.662    29.562    6.59     16.78        0.0        0.5          0/0/0
replay-4096      candidate    29.814    30.514    29.158    30.538    4.63     17.17        0.0        0.5          0/0/0

--- Series 2: candidate vs base (positive delta = candidate slower) ---
case              p50 delta%  p95 delta%           status
concurrency-1           1.08       -0.64               ok
concurrency-6          -0.56       -2.38               ok
concurrency-16          0.42        0.58               ok
cancel-16              37.49       -8.31          p50>15%
replay-4096             3.43        3.36               ok

=== Summary ===
Terminal event losses (all runs): 0
Repeated candidate regression >15% in both series: cancel-16 (p50)
Action: investigate the repeated regressions before accepting.
~~~

## Perfil de pruebas inicial

~~~text
M23-T3 benchmark report (offline FakeBackend; 1 warmup + 10 repetitions per series)
Times in ms; memory in MiB; I/O in KiB. Process peak memory and I/O cover warmup plus measured runs.
Dispersion = (max - min) / p50 * 100. Cancellation cases report stop-to-terminal latency as p50/p95.
Terminal columns are expected/observed/losses summed or constant per run.
Process sampling mode(s): windows-ctypes

=== Series 1 ===
case             role            p50       p95       min       max   disp%    memMiB     ioRKiB     ioWKiB    term(e/o/l)
concurrency-1    base        318.592   339.032   309.555   341.312    9.97     10.78        0.0        0.5        20/20/0
concurrency-1    candidate   313.098   348.001   309.560   365.754   17.95     23.32        0.0        0.5        20/20/0
concurrency-6    base         62.446    63.689    61.382    64.098    4.35     10.91        0.0        0.5        20/20/0
concurrency-6    candidate    62.702    63.729    61.747    64.029    3.64     11.40        0.0        0.6        20/20/0
concurrency-16   base         31.504    32.059    30.253    32.143    6.00     10.86        0.0        0.5        20/20/0
concurrency-16   candidate    30.773    31.511    30.136    31.544    4.58     11.46        0.0        0.5        20/20/0
cancel-16        base          0.595     0.649     0.578     0.667   15.07     10.71        0.0        0.5        16/16/0
cancel-16        candidate     0.726     0.829     0.688     0.845   21.55     11.41        0.0        0.5        16/16/0
replay-4096      base        198.621   206.047   193.210   208.850    7.87     19.74        0.0        0.5          0/0/0
replay-4096      candidate   203.281   205.542   199.198   206.472    3.58     20.40        0.0        0.5          0/0/0

--- Series 1: candidate vs base (positive delta = candidate slower) ---
case              p50 delta%  p95 delta%           status
concurrency-1          -1.72        2.65               ok
concurrency-6           0.41        0.06               ok
concurrency-16         -2.32       -1.71               ok
cancel-16              21.92       27.76 p50>15%, p95>15%
replay-4096             2.35       -0.24               ok

=== Series 2 ===
case             role            p50       p95       min       max   disp%    memMiB     ioRKiB     ioWKiB    term(e/o/l)
concurrency-1    base        318.994   351.907   309.501   359.715   15.74     10.80        0.0        0.5        20/20/0
concurrency-1    candidate   311.422   328.254   309.960   330.070    6.46     11.45        0.0        0.5        20/20/0
concurrency-6    base         61.909    63.792    60.567    64.157    5.80     10.81        0.0        0.5        20/20/0
concurrency-6    candidate    62.140    64.487    60.505    64.883    7.05     11.47        0.0        0.5        20/20/0
concurrency-16   base         31.287    32.109    30.805    32.182    4.40     10.91        0.0        0.5        20/20/0
concurrency-16   candidate    30.818    31.956    30.428    31.969    5.00     11.46        0.0        0.5        20/20/0
cancel-16        base          0.651     0.719     0.609     0.743   20.55     10.68        0.0        0.5        16/16/0
cancel-16        candidate     0.706     0.873     0.690     0.960   38.25     11.35        0.0        0.5        16/16/0
replay-4096      base        197.571   200.269   192.378   200.759    4.24     19.68        0.0        0.5          0/0/0
replay-4096      candidate   199.351   202.617   197.926   203.249    2.67     20.22        0.0        0.5          0/0/0

--- Series 2: candidate vs base (positive delta = candidate slower) ---
case              p50 delta%  p95 delta%           status
concurrency-1          -2.37       -6.72               ok
concurrency-6           0.37        1.09               ok
concurrency-16         -1.50       -0.47               ok
cancel-16               8.40       21.39          p95>15%
replay-4096             0.90        1.17               ok

=== Summary ===
Terminal event losses (all runs): 0
Repeated candidate regression >15% in both series: cancel-16 (p95)
Action: investigate the repeated regressions before accepting.
~~~
