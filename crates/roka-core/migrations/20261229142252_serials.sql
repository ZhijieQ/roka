-- The number on somebody else's paper is kept as it was written, and two are the same where this is: in capitals, without blanks and
-- what nobody sees, wide letters made narrow, every dash a hyphen (roka_values::Serial does the same). What no two rows may have the same
-- is said with it: CREATE UNIQUE INDEX ... (roka.serial(their_no)). Nearly all are ASCII, and those are done in a sixth of the time.
CREATE FUNCTION roka.serial(written text) RETURNS text IMMUTABLE STRICT PARALLEL SAFE LANGUAGE sql RETURN CASE
  WHEN written COLLATE "C" ~ '^[ -~]*$' THEN upper(replace(written, ' ', '') COLLATE "C")
  ELSE upper(translate(written,
    U&'\ff01\ff02\ff03\ff04\ff05\ff06\ff07\ff08\ff09\ff0a\ff0b\ff0c\ff0d\ff0e\ff0f\ff10\ff11\ff12\ff13\ff14\ff15\ff16\ff17\ff18\ff19\ff1a\ff1b\ff1c\ff1d\ff1e\ff1f\ff20\ff21\ff22\ff23\ff24\ff25\ff26\ff27\ff28\ff29\ff2a\ff2b\ff2c\ff2d\ff2e\ff2f\ff30\ff31\ff32\ff33\ff34\ff35\ff36\ff37\ff38\ff39\ff3a\ff3b\ff3c\ff3d\ff3e\ff3f\ff40\ff41\ff42\ff43\ff44\ff45\ff46\ff47\ff48\ff49\ff4a\ff4b\ff4c\ff4d\ff4e\ff4f\ff50\ff51\ff52\ff53\ff54\ff55\ff56\ff57\ff58\ff59\ff5a\ff5b\ff5c\ff5d\ff5e'
      || U&'\2010\2011\2012\2013\2014\2015\2212'
      || U&'\0001\0002\0003\0004\0005\0006\0007\0008\0009\000a\000b\000c\000d\000e\000f\0010\0011\0012\0013\0014\0015\0016\0017\0018\0019\001a\001b\001c\001d\001e\001f\0020\007f\0080\0081\0082\0083\0084\0085\0086\0087\0088\0089\008a\008b\008c\008d\008e\008f\0090\0091\0092\0093\0094\0095\0096\0097\0098\0099\009a\009b\009c\009d\009e\009f\00a0\00ad\1680\2000\2001\2002\2003\2004\2005\2006\2007\2008\2009\200a\200b\200c\200d\200e\200f\2028\2029\202a\202b\202c\202d\202e\202f\205f\2060\3000\feff',
    U&'!"#$%&''()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~-------') COLLATE pg_unicode_fast) COLLATE "C"
END;

-- Nothing else keeps what comes of it: a migration that has it say otherwise calls this behind it. Where two have become one that may not
-- both be there, it fails, and names them.
CREATE FUNCTION roka.serials_anew() RETURNS void LANGUAGE plpgsql AS $$
DECLARE one regclass;
BEGIN
  FOR one IN SELECT DISTINCT d.objid FROM pg_depend d JOIN pg_class c ON c.oid = d.objid AND c.relkind = 'i'
    WHERE d.refclassid = 'pg_proc'::regclass AND d.refobjid = 'roka.serial(text)'::regprocedure AND d.classid = 'pg_class'::regclass LOOP
    EXECUTE format('REINDEX INDEX %s', one);
  END LOOP;
END $$;
