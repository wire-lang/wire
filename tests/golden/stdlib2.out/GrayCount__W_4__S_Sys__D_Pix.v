`timescale 1ns / 1ns
module GrayCount__W_4__S_Sys__D_Pix (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire [3:0] x,
    output wire [3:0] y
);
    reg [3:0] code;
    initial code = 4'd0;
    reg [3:0] first;
    initial first = 4'd0;
    reg [3:0] second;
    initial second = 4'd0;
    wire [1:0] _t41 = 2'd3;
    wire [3:0] _t42 = second >> _t41;
    wire _t43 = ^_t42;
    wire [2:0] _t25 = second[3:1];
    wire _t22 = 1'd0;
    wire [3:0] _t23 = second >> _t22;
    wire _t24 = ^_t23;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t26 = {_t25, _t24};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [1:0] _t32 = _t26[3:2];
    wire _t27 = 1'd1;
    wire [3:0] _t28 = second >> _t27;
    wire _t29 = ^_t28;
    wire _t30 = _t26[0];
    wire [1:0] _t31 = {_t29, _t30};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t33 = {_t32, _t31};
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t39 = _t33[3];
    wire [1:0] _t34 = 2'd2;
    wire [3:0] _t35 = second >> _t34;
    wire _t36 = ^_t35;
    wire [1:0] _t37 = _t33[1:0];
    wire [2:0] _t38 = {_t36, _t37};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t40 = {_t39, _t38};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [2:0] _t44 = _t40[2:0];
    wire [3:0] _t45 = {_t43, _t44};
    wire [3:0] _t1 = _t45;
    wire [3:0] _t5 = x;
    wire _t6;
    wire [3:0] _t7 = x;
    wire [3:0] _t8;
    wire [3:0] _t9 = 4'd1;
    wire [3:0] _t10 = _t8 + _t9;
    wire _t11 = x == _t10;
    wire _t12 = _t6 | _t11;
    wire [3:0] _t13 = x;
    wire [3:0] _t14;
    wire [3:0] _t15 = 4'd1;
    wire [3:0] _t16 = _t14 - _t15;
    wire _t17 = x == _t16;
    wire _t18 = _t12 | _t17;
    wire _t19 = 1'd1;
    wire [3:0] _t20 = x >> _t19;
    wire [3:0] _t21 = x ^ _t20;
    always @(posedge clk) begin
        if (rst) begin
            code <= 4'd0;
        end else begin
            code <= _t21;
        end
    end
    always @(posedge pclk) begin
        if (prst) begin
            first <= 4'd0;
            second <= 4'd0;
        end else begin
            first <= code;
            second <= first;
        end
    end
    stable__T_u4__D_Sys _i0 (.clk(clk), .rst(rst), .x(_t5), .y(_t6));
    past__N_1__T_u4__D_Sys _i1 (.clk(clk), .rst(rst), .x(_t7), .y(_t8));
    past__N_1__T_u4__D_Sys _i2 (.clk(clk), .rst(rst), .x(_t13), .y(_t14));
`ifndef SYNTHESIS
    always @(posedge clk) begin
        if (!(rst)) begin
            if (!_t18) $error("the count changes by more than one between edges");
        end
    end
`endif
    assign y = _t1;
endmodule
