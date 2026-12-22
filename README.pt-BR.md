# dejalog

[![ci](https://github.com/LeonardoPizzoquero/dejalog/actions/workflows/ci.yml/badge.svg)](https://github.com/LeonardoPizzoquero/dejalog/actions/workflows/ci.yml)

**Seus logs já viram tudo isso antes. O dejalog comprime logs e JSON em linhas em arquivos várias vezes
menores que os do `xz` ou do `zstd`, sem perder um byte. Escrito em Rust, sem dependências.**

[English](README.md)

```
$ dejalog compress app.log
app.log: 73417506 -> 440763 bytes, 166.6x smaller, 2.3 MB/s
$ dejalog grep "Failed password" app.log.deja -c
```

O preço é o tempo: **cerca de 1 MB/s por thread, para comprimir e para restaurar.** Ele serve para logs
que você precisa guardar, mas quase nunca abre: arquivo morto, auditoria, backup, transferências lentas
ou caras.

## Resultados

Medidos **uma única vez**, com o código congelado, em oito coleções que não tinham sido abertas antes.
São os primeiros 128 MB de cada uma; os números dizem quantas vezes o arquivo ficou menor:

| Log | `zstd --ultra -22 --long` | `xz -9e` | DeLog | **dejalog** | Velocidade |
|---|---|---|---|---|---|
| Spark | 25,6 | 29,2 | 60,2 | **103,6** | 2,4 MB/s |
| Thunderbird | 25,3 | 30,3 | 67,7 | **154,6** | 3,5 MB/s |
| Windows | 307,8 | 355,5 | 797,4 | **917,5** | 6,5 MB/s |
| HDFS v2 | 29,6 | 36,0 | 92,6 | **145,6** | 2,9 MB/s |
| Android v2 | 24,6 | 27,1 | 45,6 | **71,6** | 2,7 MB/s |
| CockroachDB (JSON) | 26,4 | 28,3 | 10,6 | **51,4** | 1,6 MB/s |
| MongoDB (JSON) | 123,3 | 135,4 | 1.531 | **2.332** | 5,3 MB/s |
| Eventos do Spark (JSON) | 59,6 | 59,9 | 96,5 | **131,2** | 2,7 MB/s |

Todos os arquivos voltaram idênticos. A velocidade é a de comprimir com 4 threads num Ryzen 5 3500X; restaurar leva
o mesmo tempo. O dejalog rodou com os seus padrões, e o [DeLog](https://arxiv.org/abs/2601.15084), com o arquivo inteiro num bloco só.
Os arquivos são de 1,8 a 17 vezes menores que os do `xz`, e de 1,1 a 4,8 vezes menores que os do DeLog.

<details>
<summary>Os logs usados para escolher o método</summary>

Arquivos inteiros. O dejalog foi desenvolvido com eles, então os números o favorecem. "Melhor publicado" é o
maior número de cada arquivo em três artigos de 2026 ([LogFold](https://arxiv.org/abs/2603.20618),
[LogPrism](https://arxiv.org/abs/2601.17482), [DeLog](https://arxiv.org/abs/2601.15084)); eles comprimem
blocos de 100 mil linhas, o que custa um pouco de tamanho.

| Log | Melhor publicado | DeLog, arquivo inteiro | dejalog, um bloco |
|---|---|---|---|
| Zookeeper | 154,9 | 156,8 | **261,8** |
| OpenSSH | 113,3 | 110,8 | **173,1** |
| Hadoop | 91,0 | 93,4 | **161,7** |
| Mac | 49,4 | 54,1 | **110,3** |
| Android | 32,8 | não medido | **98,2** |
| HealthApp | 56,6 | 56,3 | **96,3** |
| Apache | 64,3 | 59,7 | **82,3** |
| HPC | 47,0 | 45,6 | **61,1** |
| Linux | 38,3 | 30,4 | **52,5** |
| Proxifier | 30,8 | 31,1 | **47,3** |
| OpenStack | 23,8 | 23,8 | **31,8** |

`python benchmarks/run.py` repete os menores contra `xz` e `zstd`.
</details>

**Onde ele perde**
- **Tamanho:** o [paq8px](https://github.com/hxim/paq8px) ainda faz arquivos menores (57,1 contra 52,5 no Linux,
  54,5 contra 47,3 no Proxifier), a uns 5 kB/s nesta máquina.
- **Velocidade:** o `zstd` restaura centenas de vezes mais rápido, e o DeLog comprime de 5 a 10 MB/s.
- **Memória:** até 700 MB por thread.
- Não comparados: CLP e OpenZL.

## Instalação

Cada [release](https://github.com/LeonardoPizzoquero/dejalog/releases) traz programas prontos para Linux,
Windows e macOS. Com Rust 1.85 ou mais novo:

```bash
cargo install --git https://github.com/LeonardoPizzoquero/dejalog
```

## Uso

```bash
dejalog compress app.log                # cria app.log.deja e mantém app.log
dejalog test app.log.deja               # restaura na memória e confere cada bloco
dejalog decompress app.log.deja         # traz app.log de volta
dejalog grep "error 17" app.log.deja -n # mostra as linhas com o texto e seus números
kubectl logs my-pod | dejalog compress - > pod.log.deja
```

`-b MB` define quanto é comprimido junto (padrão 16): mais faz arquivos menores, menos deixa mais threads
trabalhar. `-t N` define as threads (padrão: os processadores, no máximo 4). `dejalog --help` mostra o resto.

O `grep` procura um texto fixo, não padrões, e restaura o arquivo na memória para isso.

**Para buscar com frequência, comprima com `--index`.** Cada bloco passa a levar a lista das suas palavras, e o
`grep` só restaura os blocos que podem ter o texto. Em 128 MB de logs do HDFS, com 4 threads:

| | Tamanho | Um código raro | Um texto que não existe | Uma palavra comum |
|---|---|---|---|---|
| sem índice | 0,88 MB | 50 s | 50 s | 50 s |
| com `--index` | 1,15 MB | 20 s | 0,6 s | 50 s |

Restaurar um bloco de 16 MB leva quase todos os 20 segundos, seja qual for o tamanho do arquivo. Blocos menores
(`-b 4`) respondem antes e comprimem um pouco menos. O índice acrescentou 8% a um log de SSH e 31% aqui. Arquivos com
índice precisam do dejalog 0.2.

No Rust:

```rust
let packed = dejalog::compress(&log, &dejalog::Options::default());
let log = dejalog::decompress(&packed)?;
```

`compress_stream`, `decompress_stream` e `search` trabalham com arquivos de qualquer tamanho.

## Como funciona

1. **Um log é uma sequência de unidades**: uma palavra e o caractere que a termina.
2. **Primeiro, os candidatos.** O que havia neste mesmo lugar em linhas anteriores? Depois da mesma palavra? O
   que veio depois da linha mais parecida com esta? Até 14 candidatos são testados: "é este?". Num log, a
   primeira resposta é quase sempre sim, e um "sim" certo custa uma pequena parte de um bit.
3. **Números andam.** Horários, contadores e códigos são escritos como a diferença para um número anterior,
   escolhido pelo que tem saído mais barato naquele lugar, inclusive com "vai um" (59.990 → 60.005).
4. **Campos decidem campos.** Cada lugar aprende qual campo anterior da linha entrega o seu valor: o mesmo
   usuário, a mesma porta.
5. **O resto é soletrado** bit a bit, ao lado dos textos anteriores com que se parece.
6. Cada resposta tem uma probabilidade, misturada a partir de muitas estatísticas que aprendem no caminho. Um
   codificador aritmético guarda só a surpresa. Para restaurar, o mesmo modelo roda de novo e faz as mesmas
   perguntas.

O arquivo é feito de blocos independentes, cada um com CRC-32 dos bytes comprimidos e dos originais.

## Como foi feito

A ideia de unidades, candidatos e diferenças entre números foi escrita à mão. Depois, o
[evolab](https://github.com/LeonardoPizzoquero/evolab) deixou o Claude Opus 5.6 mudar o programa 60 vezes, guardou o
que diminuía os logs de desenvolvimento e recusou o que não os restaurava exatamente. Em partes de logs que o loop
nunca viu, a taxa média foi de 74,6 para 96,6. O resultado foi reescrito nesta biblioteca, conferido byte a byte e
congelado antes do teste acima.

Ele se apoia em técnicas conhecidas: mistura de contextos, contadores com hash, mapas adaptativos de probabilidade e
mistura logística vêm da família [PAQ](https://mattmahoney.net/dc/), de Matt Mahoney, e de quem a ampliou. Os logs vêm
do [Loghub](https://github.com/logpai/loghub) e das bases do [CLP](https://github.com/y-scope/clp), ambos CC BY 4.0.

## Para agentes de IA

O [`llms.txt`](llms.txt) explica o uso, e há uma [skill](skills/dejalog/SKILL.md). Para mexer no código, leia o
[`AGENTS.md`](AGENTS.md).

## Licença

MIT
