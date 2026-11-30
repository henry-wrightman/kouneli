//! `kounelid`'s usage text (decision register D34, D68, D104, D111, D116).

/// The usage text.
pub const USAGE: &str = "usage: kounelid run --data DIR [--listen ADDR]... [--connect ADDR]...
                [--udp BIND,BROADCAST]... [--aspect NAME]... [--transport]
                [--no-prove-deliveries] [--no-links] [--kouneli-mode]
                [--inbound-messages N] [--inbound-bytes N]
                [--aspect-messages NAME=N]...
                [--rnode PORT --region REGION --frequency HZ --bandwidth HZ
                 --spreading-factor SF --coding-rate 5-8 --tx-power DBM]
                [[--kiss PORT --kiss-baud BAUD | --kiss-tcp IP:PORT]
                 --kiss-region REGION --kiss-frequency HZ --kiss-width HZ
                 --kiss-bit-rate BPS --kiss-tx-power DBM --kiss-max-frame BYTES
                 [--kiss-flow-control] [--kiss-tx-delay MS]
                 [--kiss-persistence 0-255] [--kiss-slot-time MS]
                 [--kiss-tx-tail MS]]
                [--callsign CALLSIGN [--identify-every MINUTES]]
                [--gateway ADDR [--gateway-origin ORIGIN]...
                 [--gateway-connections N]] [--interfaces N]
                [--listen-connections N] [--listen-per-address N]
                [--listen-per-site N] [--listen-peers FILE [--listen-kept N]]
       kounelid status --data DIR
       kounelid send --data DIR --to DESTINATION [--class CLASS] TEXT
       kounelid subscribe --data DIR --aspect NAME
       kounelid help";
