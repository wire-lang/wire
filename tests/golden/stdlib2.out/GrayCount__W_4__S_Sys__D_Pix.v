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
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t24 = {second[3:1], ^(second >> 0)};
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t31 = {_t24[3:2], {^(second >> 1), _t24[0]}};
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t38 = {_t31[3], {^(second >> 2), _t31[1:0]}};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] _t6;
    wire _t8;
    wire _t16 = _t8 | (x == _t6 + 4'd1) | (x == _t6 - 4'd1);
    always @(posedge clk) begin
        if (rst) begin
            code <= 4'd0;
        end else begin
            code <= x ^ x >> 1;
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
    past__N_1__T_u4__D_Sys \before (.clk(clk), .rst(rst), .x(x), .y(_t6));
    stable__T_u4__D_Sys _i1 (.clk(clk), .rst(rst), .x(x), .y(_t8));
`ifndef SYNTHESIS
    always @(posedge clk) begin
        if (!(rst)) begin
            if (!_t16) $error("the count changes by more than one between edges");
        end
    end
`endif
    assign y = {^(second >> 3), _t38[2:0]};
endmodule
