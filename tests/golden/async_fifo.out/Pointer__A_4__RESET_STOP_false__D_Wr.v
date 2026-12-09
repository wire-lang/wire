// Pointer::<4, false, Wr>  (src/root.wire)
`timescale 1ns / 1ns
module Pointer__A_4__RESET_STOP_false__D_Wr (
    /* verilator lint_off SYNCASYNCNET */
    input wire wclk,
    input wire wrst_n,
    input wire inc,
    input wire [4:0] limit,
    output wire stop,
    /* verilator lint_off SYMRSVDWORD */
    output wire near,
    /* verilator lint_on SYMRSVDWORD */
    output wire [3:0] addr,
    output wire [4:0] ptr
);
    reg [4:0] count;
    reg [4:0] code;
    reg at_limit;
    reg before_limit;
    wire [4:0] next = inc & ~at_limit ? count + 5'd1 : count;
    wire [4:0] code_t0 = next ^ next >> 1;
    wire [4:0] before_limit_t0 = next + 5'd1;
    always @(posedge wclk or negedge wrst_n) begin
        if (!wrst_n) begin
            count <= 5'd0;
            code <= 5'd0;
            at_limit <= 1'b0;
            before_limit <= 1'b0;
        end else begin
            count <= next;
            code <= code_t0;
            at_limit <= code_t0 == limit;
            before_limit <= (before_limit_t0 ^ before_limit_t0 >> 1) == limit;
        end
    end
`ifndef SYNTHESIS
    wire _t0 = code == (count ^ count >> 1);
    always @(posedge wclk) begin
        if (!(!wrst_n)) begin
            if (!_t0) $error("the pointer is not the Gray code of the count");
        end
    end
`endif
    assign stop = at_limit;
    assign near = before_limit;
    assign addr = count[3:0];
    assign ptr = code;
    /* verilator lint_on SYNCASYNCNET */
endmodule
