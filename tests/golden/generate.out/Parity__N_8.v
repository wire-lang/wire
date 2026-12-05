`timescale 1ns / 1ns
module Parity__N_8 (
    input wire [7:0] a,
    output wire odd
);
    wire _t20 = 1'd0;
    wire _t3 = _t20;
    wire _t21 = a[0];
    wire _t22 = _t3 ^ _t21;
    wire _t4 = _t22;
    wire _t23 = a[1];
    wire _t24 = _t4 ^ _t23;
    wire _t5 = _t24;
    wire _t25 = a[2];
    wire _t26 = _t5 ^ _t25;
    wire _t6 = _t26;
    wire _t27 = a[3];
    wire _t28 = _t6 ^ _t27;
    wire _t7 = _t28;
    wire _t29 = a[4];
    wire _t30 = _t7 ^ _t29;
    wire _t8 = _t30;
    wire _t31 = a[5];
    wire _t32 = _t8 ^ _t31;
    wire _t9 = _t32;
    wire _t33 = a[6];
    wire _t34 = _t9 ^ _t33;
    wire _t10 = _t34;
    wire _t35 = a[7];
    wire _t36 = _t10 ^ _t35;
    wire _t11 = _t36;
    wire _t1 = _t11;
    wire [1:0] _t12 = {_t4, _t3};
    wire [2:0] _t13 = {_t5, _t12};
    wire [3:0] _t14 = {_t6, _t13};
    wire [4:0] _t15 = {_t7, _t14};
    wire [5:0] _t16 = {_t8, _t15};
    wire [6:0] _t17 = {_t9, _t16};
    wire [7:0] _t18 = {_t10, _t17};
    wire [8:0] _t19 = {_t11, _t18};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] ripple = _t19;
    /* verilator lint_on UNUSEDSIGNAL */
    assign odd = _t1;
endmodule
