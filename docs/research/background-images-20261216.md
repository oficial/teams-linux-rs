# Imagens de fundo em chamadas — levantamento (16/12/2026)

## 1. Resumo

A feature é viável e reaproveita quase todo o pipeline do desfoque de fundo já
existente. O modelo de segmentação atual (MediaPipe Selfie Segmenter) já produz a
máscara de pessoa; hoje essa máscara é usada para misturar o quadro nítido com uma
versão desfocada. Para imagem de fundo, basta trocar a fonte do "fundo" de
`blur` para uma imagem RGBA pré-escalada, mantendo a mesma máscara e o mesmo
refinamento temporal.

- **MVP estimado:** 2–3 dias de trabalho focado.
- **Versão completa (presets, polimento, testes de hardware):** 3–5 dias.
- **Principal ganho:** não exige novo modelo, nova dependência de runtime nem
  upload de imagem; tudo continua local.
- **Principal risco:** a qualidade da máscara fica mais exposta do que no blur
  (halo em cabelo, óculos e mãos).
- **Decisão de escopo mais importante:** aplicar também no caminho legado de
  vídeo (`call_video`, RTP direto) ou apenas no caminho `libwebrtc-av`, que é o
  usado hoje com o atalho instalado.

## 2. Como o fundo é processado hoje

Fluxo atual do vídeo local:

1. `video::Preview` abre a câmera V4L2 via FFmpeg e lê `rawvideo` RGBA em
   `1280×720` (`src/video.rs`, `WIDTH`/`HEIGHT`).
2. `read_frames` mantém uma thread de captura drenando a câmera e uma thread
   `teams-camera-blur` que sempre pega o quadro mais novo.
3. `BackgroundBlurProcessor::process_frame` (`src/background_blur.rs`) roda o
   modelo e compõe o quadro:
   - máscara `256×144` (rede neural);
   - refinamento espacial 3×3 + suavização temporal adaptativa;
   - downscale 4×4, blur gaussiano separável e composição
     `mix(blur, sharp, mask)`.
4. O `Handle` resultante vai para:
   - self-view local;
   - `network_frame`, consumido por `call_webrtc::send_frames`, convertido para
     I420 e entregue ao `libwebrtc` (`src/call_webrtc.rs:514`).

Backends, em ordem (`select_engine`):

- **NPU** (OpenVINO) para a máscara + **GPU** (wgpu compute) para refinamento,
  blur e composição;
- **GPU** pura (wgpu, prefere iGPU — `blur_adapters`);
- **CPU** como fallback.

Controles e persistência:

- `BackgroundBlur` (`Off`, `Standard`, `Strong`) em
  `src/background_blur.rs`;
- `BlurControl` atômico compartilhado entre UI e worker, com troca ao vivo;
- preferência `Preferences::background_blur` (`src/preferences.rs`);
- UI na pré-reunião e no painel da chamada
  (`background_blur_controls`, `src/meeting.rs:1981`);
- mensagem `SelectBackgroundBlur` (`src/main.rs:18195`).

### Observações importantes

- O código atual processa **1280×720**, embora o documento de blur de 08/12
  ainda fale em 640×480. O doc antigo deve ser corrigido ou complementado.
- O caminho `libwebrtc-av` recebe o quadro já composto via `network_frame`.
- O caminho legado `call_video` (RTP direto) usa o encoder FFmpeg lendo a V4L2
  diretamente (`camera_codec::Encoder::start`) e **não** recebe a composição.
  Ou seja, blur (e futura imagem) só valem nesse caminho se o encoder passar a
  consumir RGBA composto por stdin ou se um filtro FFmpeg equivalente for
  adicionado. Isso já é uma limitação atual do blur, não uma regressão da
  feature.
- O self-view é espelhado; o envio não. A imagem de fundo é composta antes do
  espelhamento, então ela aparece espelhada apenas na prévia local — o remoto vê
  a imagem na orientação correta.

## 3. Escopo proposto

### MVP

- Novo modo **Imagem** ao lado de `Desligado`, `Desfoque padrão` e
  `Desfoque forte`.
- Escolher um arquivo local (PNG, JPEG, WebP, BMP; GIF usa o primeiro quadro).
- Preview em tempo real na pré-reunião e durante a chamada.
- Persistir a escolha e restaurar no próximo início.
- Fallback seguro: se o arquivo sumir ou não decodificar, voltar para
  `Desligado` com aviso claro.
- Nada é enviado à Microsoft; a imagem fica só na máquina e só os pixels
  compostos saem no vídeo.

### Depois do MVP

- Presets gerados em código (gradientes/blocos de cor), sem assets e sem
  licenças de terceiros.
- Histórico de imagens recentes.
- Ajuste de enquadramento (`cover` × `contain`).
- Suavização extra da borda da máscara ("edge blur") para reduzir halo.
- Atalho de teclado e seleção por dispositivo.

### Fora de escopo por ora

- Compatibilidade com Windows.
- Upload da imagem para o Teams ou armazenamento em nuvem.
- Vídeo de fundo.
- Segmentação por pessoa ou remoção de objetos.
- Aplicar no caminho legado `call_video` (a menos que o usuário confirme que
  esse caminho ainda é usado em algum cenário real).

## 4. Arquitetura técnica proposta

### 4.1 Modelo de controle

Adicionar o modo ao enum existente para não quebrar preferências antigas:

```rust
pub enum BackgroundBlur {
    Standard,
    Strong,
    Image,      // novo; serde: "image"
    #[default]
    #[serde(other)]
    Off,
}
```

- `is_enabled()` passa a ser verdadeiro para `Image`.
- `blur_radius()`/`blur_passes()` retornam 0 para `Image`.
- `as_u8()`/`from_u8()` ganham o valor 3 (usado pelo `AtomicU8`).
- `ALL` inclui `Image`; a UI decide se mostra o botão só quando há imagem
  selecionada.

Imagem compartilhada:

```rust
pub struct BackgroundImage {
    pub width: u32,              // 1280
    pub height: u32,             // 720
    pub rgba: Arc<[u8]>,         // RGBA já em cover 1280×720
    pub thumbnail: iced::widget::image::Handle, // para a UI
    pub source: Option<PathBuf>, // caminho original (para exibir/renomear)
}
```

`BlurControlState` ganha:

```rust
image: Mutex<Option<Arc<BackgroundImage>>>,
image_generation: AtomicU64, // evita reupload na GPU a cada frame
```

e `BlurControl` ganha `set_image`/`image`. O `BackgroundBlurProcessor` lê a
imagem uma vez por quadro (clonar `Arc` é barato) e passa
`Option<&BackgroundImage>` para o backend.

Propagação:

- `state.blur_control` é o controle da prévia da pré-reunião.
- Cada `native_call::Client` cria seu próprio `Control`
  (`src/native_call.rs:595`); hoje só recebe o modo via
  `set_background_blur`. Adicionar `set_background_image` e chamar nos dois
  pontos em que o cliente é iniciado (`src/main.rs:14593` e `14646`), além do
  handler de seleção.

### 4.2 GPU (wgpu)

O pipeline já tem 7 storage buffers + 1 uniform no bind group de imagem. O
limite padrão de `max_storage_buffers_per_shader_stage` é 8, então cabe
**exatamente mais um** storage buffer. Não adicionar dois.

Mudanças:

- `assets/shaders/background_blur_img.wgsl`:
  - novo binding `@group(0) @binding(8) var<storage, read> bg_rgba: array<u32>;`
  - usar o `_pad0` de `ImgParams` como `bg_mode` (0 = blur, 1 = imagem);
  - em `img_composite`, escolher a fonte do fundo:
    ```wgsl
    var background = blurred;
    if (p.bg_mode != 0u) {
        background = unpack_rgb(bg_rgba[idx]);
    }
    let out_rgb = mix(background, sharp, mask);
    ```
- `WgpuBlurPipeline`:
  - buffer `bg_rgba_buf` de `FRAME_WIDTH * FRAME_HEIGHT * 4` (3,7 MB);
  - entrada 8 no `img_bind`;
  - `bg_generation` para só fazer `queue.write_buffer` quando a imagem mudar;
  - `encode_blur_and_composite` pula `img_downsample`, `img_blur_h` e
    `img_blur_v` quando `mode == Image` (a composição lê a imagem direto).
- Verificar o limite do adaptador; se
  `max_storage_buffers_per_shader_stage < 8`, cair para CPU ou recusar o modo
  imagem com mensagem clara. Na prática, Iris Xe/Vulkan suporta 8.

Custo esperado: o modo imagem é **mais barato** que o blur, porque elimina o
downsample e as duas passadas gaussianas; sobra pré-processamento + rede +
composição.

### 4.3 CPU (fallback)

- `CpuBlurPipeline::compose_with_raw_mask` e `process` ganham
  `background: Option<&[u8]>`.
- No modo imagem, pular downsample/blur e fazer:
  `out = bg[p] * (1 - mask) + sharp * mask`.
- O fallback continua funcional, mas em 1280×720 é lento; manter o selo `CPU`
  visível e considerar aviso de baixa taxa de quadros.

### 4.4 Carregamento e validação da imagem

Reutilizar o que já existe em `src/images.rs`:

- `image_codec` com `Limits` (`max_alloc` 256 MB, 16384×16384, 64 MP);
- limite de 32 MB por arquivo (`MAX_BYTES`);
- `imageops::resize`/crop para cover 1280×720;
- thumbnail ~160×90 para o controle.

Formatos: PNG, JPEG, WebP, BMP; GIF usa o primeiro quadro; TIFF pode ser aceito
se já estiver no decoder, mas não é prioridade. Rejeitar SVG/HEIC e animações.

Decodificação e redimensionamento devem rodar em worker
(`background::run_interactive_value`), nunca na thread da UI. O resultado volta
por uma mensagem nova, por exemplo:

```rust
BackgroundImageLoaded(Result<Arc<BackgroundImage>, String>)
```

Seletor de arquivo:

- reutilizar `images::choose_attachment_path` (portal `ashpd` + fallback
  `zenity`/`kdialog`) e validar a extensão depois; ou
- criar `choose_background_image_path` com filtro de imagens para melhor UX.

### 4.5 UI

- Renomear `background_blur_controls` para `background_controls` e receber
  também a imagem selecionada/estado de carregamento.
- Layout sugerido na pré-reunião e no painel da chamada:
  - linha de modos: `Desligado` · `Padrão` · `Forte` · `Imagem…`;
  - quando `Imagem` estiver ativo: thumbnail + nome do arquivo + `Remover`;
  - spinner enquanto decodifica; erro em texto secundário.
- O preview da pré-reunião já usa o mesmo `BlurControl`; ao selecionar a
  imagem, o próximo quadro já sai composto, sem reiniciar a câmera.
- i18n: adicionar as strings em `locales/pt-BR.json` (o inglês é a fonte).

### 4.6 Preferências

Adicionar:

```rust
pub background_image: Option<String>, // caminho ou id da cópia local
```

Duas opções de persistência:

1. **Só o caminho** (simples, sem duplicar arquivo). Quebra se o usuário mover
   ou apagar a imagem.
2. **Cópia local** em `~/.local/share/teams-linux-rs/backgrounds/` com hash e
   limite de tamanho (recomendado). Robusto a mover/apagar o original; continua
   totalmente local; o "Remover" apaga a cópia.

Recomendação: cópia local com limite (ex.: 20 MB) e nome derivado do hash,
mantendo o caminho original apenas para exibição. A decisão fica registrada na
seção 10.

`normalize()` deve garantir:

- `background_blur == Image` sem imagem válida → `Off`;
- caminho inexistente/ilegível → `Off` + aviso na próxima abertura;
- nunca bloquear a inicialização por causa da imagem.

## 5. Experiência do usuário

Fluxo desejado:

1. Câmera ligada → seção **Fundo**.
2. Escolher **Imagem…** → seletor do sistema.
3. Miniatura aparece; preview atualiza em ~1 quadro.
4. Fechar/reabrir o app mantém a escolha.
5. Se o arquivo sumir, o app volta para `Desligado` e explica o motivo.

Detalhes:

- mostrar o backend ativo (`GPU`/`NPU`/`CPU`) como hoje;
- não mostrar caminho completo em logs/trace;
- deixar claro que a imagem é local e não é enviada como arquivo;
- o espelhamento da prévia é esperado (o remoto vê a orientação correta).

## 6. Desempenho e memória

Baseline atual (doc de 08/12, 640×480; medir de novo em 1280×720):

- NPU + GPU: p50 ≈ 4,6 ms;
- GPU pura: p50 ≈ 7–17 ms;
- CPU: p50 ≈ 49 ms (640×480).

Para imagem de fundo:

- remove downsample + blur; estimativa de **8–20 ms** na Iris Xe em 1280×720,
  dentro do orçamento de 33 ms para 30 fps;
- memória: +3,7 MB de RAM e +3,7 MB de VRAM por imagem selecionada;
- thumbnail: ~57 KB;
- o pool de frames (`frame_pool`) não muda;
- o upload para a GPU acontece só na troca de imagem, não por quadro.

O fallback CPU não é adequado para 30 fps em 1280×720; a feature deve continuar
funcionando, mas com taxa baixa e aviso.

## 7. Riscos e mitigação

| Risco | Impacto | Mitigação |
|---|---|---|
| Máscara imprecisa (cabelo, óculos, mãos) | halo/recorte visível | manter feather atual, testar em câmera real, avaliar "edge blur" depois |
| Limite de 8 storage buffers | modo imagem não inicializa | checar limite do adaptador e cair para CPU/desligar com aviso |
| Caminho legado `call_video` sem composição | imagem não aparece em alguns cenários | confirmar se o caminho ainda é usado; se sim, planejar encoder por stdin |
| Arquivo movido/apagado | fundo quebrado no próximo início | cópia local ou fallback para `Off` com aviso |
| Privacidade do caminho em `preferences.json` | exposição local | não logar caminho; opção de cópia com nome por hash |
| Licença de imagens de preset | problema de distribuição | gerar gradientes em código, sem assets |
| Cores/ICC e orientação EXIF | imagem com cor/rotação errada | decodificar para RGBA e aplicar orientação; ignorar ICC (documentar) |
| GIF animado | comportamento inesperado | usar primeiro quadro e informar |

## 8. Plano de trabalho

1. **Núcleo (1,5–2 d)**
   - enum `Image`, `BackgroundImage`, `BlurControl::set_image`;
   - propagação para `native_call`/`call_video::Control`;
   - shader + buffer GPU + skip de blur;
   - caminho CPU;
   - testes unitários de composição.
2. **Carregamento e seletor (0,5–1 d)**
   - decode/validação/cover/thumbnail em worker;
   - seletor de arquivo;
   - mensagens de erro.
3. **UI, i18n e preferências (0,5–1 d)**
   - controles na pré-reunião e na chamada;
   - thumbnail/remover/spinner;
   - persistência e fallback.
4. **Testes, benchmark e validação (0,5–1 d)**
   - benchmark GPU/CPU em 1280×720;
   - chamada real com câmera física;
   - conferir memória e taxa de quadros.

Total: **3–5 dias**; MVP funcional em **2–3 dias**.

## 9. Testes e critérios de aceite

Testes automatizados:

- `background_image_covers_frame_without_distortion` (cover crop);
- `cpu_composite_uses_image_for_background_and_keeps_foreground`;
- `gpu_image_mode_matches_cpu_numerically` (quando houver GPU);
- `background_image_preference_roundtrips`;
- `missing_background_image_falls_back_to_off`;
- `image_mode_skips_blur_passes` (trace/contadores);
- `switching_image_while_preview_runs_updates_next_frame`.

Critérios de aceite:

- selecionar uma imagem e ver o fundo trocado em ≤ 1 s;
- 30 fps estáveis na iGPU em 1280×720;
- memória não cresce por quadro;
- reiniciar o app restaura a escolha;
- arquivo inválido/removido não quebra a chamada;
- chamada real: self-view e vídeo remoto (o que o outro participante vê)
  mostram a imagem;
- nenhum upload da imagem e nenhum caminho completo em trace.

## 10. Decisões confirmadas (17/12/2026)

1. **Escopo de transporte:** apenas o caminho `libwebrtc-av`. O controle da
   imagem é propagado por `native_call::Client::set_background_image`; o
   caminho legado `call_video` não recebe imagem.
2. **Persistência:** cópia local por hash em
   `~/.local/share/teams-linux-rs/backgrounds/` (XDG_DATA_HOME), com permissões
   0600/0700 e escrita atômica. As preferências guardam só o nome do arquivo
   local e o nome original sanitizado para exibição; nunca o caminho completo.
3. **Presets:** adiados; MVP usa apenas imagens locais.
4. **Enquadramento:** sempre `cover` (recorte central 16:9, sem distorcer).
   Orientação EXIF é aplicada antes do recorte.
5. **Formatos/limite:** PNG, JPEG, WebP, BMP, GIF (primeiro quadro) e TIFF;
   limite de 32 MB e 64 megapixels.
6. **Nome do modo:** botão `Imagem` / `Image`; textos usam
   `Imagem de fundo`. Clicar em `Imagem` com imagem carregada seleciona o modo;
   sem imagem, abre o seletor. Os controles mostram thumbnail, nome,
   `Alterar imagem…` e `Remover`, além de spinner e erro.

### Implementação

- `BackgroundBlur::Image` (`serde: "image"`, `as_u8 = 3`);
  `BlurControl::set_image`/`image` com `Mutex<Option<Arc<BackgroundImage>>>`.
- `BackgroundImage` inclui `id: u64` (sequência do processo) para a GPU evitar
  reupload por quadro; o buffer `bg_rgba_buf` é enviado só quando o `id` muda.
- Shader `background_blur_img.wgsl`: binding 8 (`bg_rgba`) e `bg_mode` no
  uniform; modo imagem pula `img_downsample`, `img_blur_h` e `img_blur_v`.
  O pipeline GPU exige `max_storage_buffers_per_shader_stage >= 8`; caso
  contrário, cai para CPU.
- Composição CPU no modo imagem: `bg * (1 - mask) + sharp * mask` direto em
  1280×720, sem downsample/blur.
- Falha ao carregar a cópia local no boot limpa a preferência, desliga o modo
  `Imagem`, remove a cópia inválida e mostra aviso nos controles; o boot não
  espera a decodificação.
- Validação: testes unitários de cover, formatos, cópia local, composição CPU,
  skip de blur, troca de imagem ao vivo, preferências/fallback e paridade
  numérica GPU×CPU (1280×720, `max_diff = 1`) passaram; build release com
  `--features libwebrtc-av` concluído.

## 11. Referências de código

- `src/background_blur.rs` — enum, controle, modelo, backends, composição.
- `assets/shaders/background_blur_img.wgsl` — pré-processamento, máscara,
  blur e composição.
- `src/video.rs` — captura, worker de blur, `read_frames`.
- `src/call_video.rs` — `Control`, `network_frame`, caminho legado.
- `src/call_webrtc.rs` — `send_frames` (RGBA → I420 → libwebrtc).
- `src/meeting.rs` — controles de pré-reunião e chamada.
- `src/preferences.rs` — persistência.
- `src/images.rs` — decode, limites, seletor de arquivo, thumbnails.
- `src/main.rs` — mensagens, propagação para o cliente da chamada.
- `docs/research/background-blur-gpu-npu-20261208.md` — arquitetura e medições
  do blur (atualizar a resolução para 1280×720).
