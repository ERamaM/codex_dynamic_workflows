# Fixtures de `m23_regression.rs`

Los escenarios de M23 T2/T4 generan sus datos en directorios temporales y no
dependen de rutas de usuario, credenciales ni procesos Codex reales. Este
directorio queda reservado para fixtures portables del test de regresión; los
canarios sintéticos se mantienen dentro del propio test y nunca representan
secretos reales.
