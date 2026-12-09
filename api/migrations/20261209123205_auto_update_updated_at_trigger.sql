-- Keep updated_at current on every table that has one, including tables created later

CREATE OR REPLACE FUNCTION set_updated_at() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.updated_at = NOW();
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION attach_updated_at_trigger(tbl regclass) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    EXECUTE format(
        'CREATE OR REPLACE TRIGGER set_updated_at BEFORE UPDATE ON %s
         FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*)
         EXECUTE FUNCTION set_updated_at()', tbl);
END;
$$;

-- Attach to (or detach from) any table a CREATE TABLE / ALTER TABLE just touched
CREATE OR REPLACE FUNCTION sync_updated_at_trigger() RETURNS event_trigger LANGUAGE plpgsql AS $$
DECLARE
    tbl regclass;
BEGIN
    FOR tbl IN
        SELECT DISTINCT cmd.objid::regclass
        FROM pg_event_trigger_ddl_commands() cmd
        JOIN pg_class rel ON rel.oid = cmd.objid
        WHERE cmd.classid = 'pg_class'::regclass AND rel.relkind IN ('r', 'p')
    LOOP
        IF EXISTS (
            SELECT 1 FROM pg_attribute
            WHERE attrelid = tbl AND attname = 'updated_at' AND NOT attisdropped
        ) THEN
            PERFORM attach_updated_at_trigger(tbl);
        ELSIF EXISTS (
            SELECT 1 FROM pg_trigger WHERE tgrelid = tbl AND tgname = 'set_updated_at'
        ) THEN
            EXECUTE format('DROP TRIGGER set_updated_at ON %s', tbl);
        END IF;
    END LOOP;
END;
$$;

DROP EVENT TRIGGER IF EXISTS sync_updated_at_trigger;
CREATE EVENT TRIGGER sync_updated_at_trigger
ON ddl_command_end WHEN TAG IN ('CREATE TABLE', 'ALTER TABLE')
EXECUTE FUNCTION sync_updated_at_trigger();

-- Backfill every existing table that already has an updated_at column
DO $$
DECLARE
    t text;
BEGIN
    FOR t IN
        SELECT table_name FROM information_schema.columns
        WHERE table_schema = 'public' AND column_name = 'updated_at'
    LOOP
        PERFORM attach_updated_at_trigger(format('%I', t)::regclass);
    END LOOP;
END;
$$;
