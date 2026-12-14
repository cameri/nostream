exports.up = async function (knex) {
  await knex.schema.createTable('nip96_files', (table) => {
    table.binary('owner_pubkey').notNullable()
    table.binary('sha256').notNullable()
    table.bigInteger('size_bytes').notNullable()
    table.text('content_type').notNullable()
    table.timestamp('created_at', { useTz: true }).notNullable().defaultTo(knex.fn.now())
    // Two owners may upload the same bytes: the file is stored once, and each of them owns it.
    table.primary(['owner_pubkey', 'sha256'])
    table.index(['sha256'])
  })
}

exports.down = async function (knex) {
  await knex.schema.dropTable('nip96_files')
}
