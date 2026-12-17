#!/bin/sh
# Writes db/schema/ledger.sql from db/schema.tmpl.
grep -v "^--" db/schema.tmpl > db/schema/ledger.sql
