# Cómo se publica Block IO

Igual que Bia: se trabaja en Forgejo, y GitHub es una copia. **Tú solo haces `git push`**; la versión, las notas y las imágenes salen solas.

```
git push ──> Forgejo ──> pruebas ──> versión ──> registry.xuty.dev/block-io   (tu cluster)
             (main)                  y notas
                │
                │ copia cada commit y cada versión
                v
             GitHub ───> pruebas ──────────────> xutyxd/block-io en Docker Hub (público)
```

- Sube siempre a Forgejo (`git.xuty.dev/xuty-lab/block-io`). La copia **borra de GitHub** las ramas y versiones que Forgejo no tenga.
- Si las pruebas o la imagen fallan, no hay versión en ningún sitio.
- La imagen vale para PC (`amd64`) y para ARM (`arm64`), como una Raspberry Pi.

## Qué versión sale

Depende de cómo empiecen los mensajes de los commits desde la última:

| Empieza por | Ejemplo | De la 1.2.3 pasa a |
|---|---|---|
| `fix:` | `fix(server): close cut uploads` | 1.2.4 |
| `feat:` | `feat(engine): choose the size of the chunks` | 1.3.0 |
| Cualquiera, con `BREAKING CHANGE:` al pie | Cambia una ruta que alguien usa | 2.0.0 |
| `docs:`, `chore:`, `refactor:`… | `docs(readme): fix a typo` | No sale versión |

La primera es la 1.0.0. En la rama `develop` salen versiones de prueba, como `1.3.0-next.1`, con la etiqueta `next` en vez de `latest`.

## La imagen

Pesa **5 MB**, y 2,3 al descargarla. Como en Node Quark, parte de `scratch`: dentro solo están el programa y las licencias. No hay sistema, ni consola, ni librerías que actualizar.

- **Para mirar dentro no hay consola.** `docker exec -it … sh` no funciona. Usa los logs, `/stats` y `/metrics`.
- **No está comprimida con UPX**, a diferencia de Node Quark. Ahorraría medio mega al descargar, pero el programa se descomprimiría entero en memoria en cada arranque y en cada comprobación de salud, cada 30 segundos.
- **Las librerías se compilan aparte.** Mientras no cambien, Docker las reutiliza: un cambio en el código tarda 17 segundos en vez de más de un minuto.

## Probarlo antes de subir

Las mismas pruebas que harán Forgejo y GitHub, sin instalar Rust:

```bash
docker build --target test .
```

Comprueba el formato, los avisos de Rust, las 120 pruebas y que la imagen arranca. La primera vez tarda unos cinco minutos.

## Dónde está cada cosa

| Fichero | Qué hace |
|---|---|
| [Dockerfile](../Dockerfile) | Compila, prueba y monta la imagen. Los pipelines solo lo llaman |
| [.forgejo/workflows/main.yml](../.forgejo/workflows/main.yml) | Pruebas, versión e imagen de tu cluster |
| [.github/workflows/main.yml](../.github/workflows/main.yml) | Pruebas y, si llega una versión, Docker Hub |
| [release.config.mjs](../release.config.mjs) | Cómo se decide la versión |
| [scripts/docker-build.mjs](../scripts/docker-build.mjs) | Construye y sube la imagen para los dos procesadores |
| [scripts/licenses.sh](../scripts/licenses.sh) | Junta las licencias de todo lo que lleva dentro el programa |

Node solo se usa en el pipeline, porque semantic-release, que decide la versión, está escrito en Node. La imagen no lo lleva.

Las claves están fuera del repositorio:

| Dónde | Clave | Para |
|---|---|---|
| Forgejo, desde `infra/xuty-dev` | `REGISTRY_USERNAME`, `REGISTRY_PASSWORD` | Subir la imagen a `registry.xuty.dev` |
| GitHub, en *Settings → Secrets → Actions* | `DOCKERHUB_USERNAME`, `DOCKERHUB_TOKEN` | Subir la imagen a Docker Hub |

## Si algo falla

| Lo que ves | Qué hacer |
|---|---|
| Fallan las pruebas | `docker build --target test .` en tu equipo da el mismo error |
| `403` al subir a `registry.xuty.dev` | El permiso tarda hasta 10 minutos en aplicarse. Repite el trabajo desde Forgejo |
| GitHub no recibe los commits | La clave de la copia ha caducado o no incluye este repositorio (README de `infra/xuty-dev`) |
| El registro está vacío tras reinstalar | En Forgejo, *Actions → Run workflow*: vuelve a crear la última versión |
