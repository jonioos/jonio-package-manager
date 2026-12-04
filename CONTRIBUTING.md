# Contribuire a JPM

## Preparare l'ambiente

Segui le dipendenze di compilazione indicate nel [README](README.md), poi clona il repository. Il progetto usa Rust, Cargo e le librerie desktop Linux.

Prima di proporre una modifica, esegui:

```sh
cargo fmt --all -- --check
cargo test --locked
cargo build --release --locked
```

I test standard non installano pacchetti. I test di integrazione contrassegnati come ignorati richiedono file locali: leggine i requisiti nel codice prima di eseguirli.

## Proporre una modifica

Apri una pull request descrivendo il problema, il comportamento risultante e le verifiche effettuate. Per modifiche all'interfaccia, includi un'immagine o una breve registrazione quando aiutano a valutare il risultato.

Per segnalare un problema, indica distribuzione, ambiente desktop, formato del pacchetto, passaggi per riprodurlo e messaggio ricevuto. Se utile, avvia `jpm --verbose` da un terminale e allega le righe pertinenti, dopo aver rimosso eventuali dati personali.
