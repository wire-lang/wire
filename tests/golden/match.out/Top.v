// Top  (match.wire)
`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire start,
    input wire [1:0] code,
    input wire [7:0] a,
    input wire [7:0] b,
    output wire busy,
    output wire [3:0] left,
    output wire [7:0] result,
    output wire [1:0] kind,
    output wire [1:0] op
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    localparam [1:0] State_Idle = 2'd0;
    localparam [1:0] State_Run = 2'd1;
    localparam [1:0] State_Done = 2'd2;
    localparam [1:0] Op_Add = 2'd0;
    localparam [1:0] Op_Sub = 2'd1;
    localparam [1:0] Op_Shl = 2'd2;
    reg [5:0] state;
    initial state = 6'd0;
    wire [1:0] state_tag = state[5:4];
    wire state_is_Run = state_tag == State_Run;
    wire [3:0] left_t0 = state[3:0];
    reg [1:0] result_t0;
    always @* begin
        case (code)
            Op_Add: result_t0 = Op_Add;
            Op_Sub: result_t0 = Op_Sub;
            Op_Shl: result_t0 = Op_Shl;
            default: result_t0 = {2{1'bx}};
        endcase
    end
    wire [1:0] kind_t0 = (8'd1 <= a) & (a <= 8'hf) ? 2'd1 : (a & 8'h80) == 8'h80 ? 2'd3 : 2'd2;
    wire [5:0] state_t0 = state_is_Run ? {State_Run, left_t0 - 4'd1} : {State_Idle, 4'd0};
    wire [5:0] state_t1 = state_is_Run & (left_t0 == 4'd0) ? {State_Done, 4'd0} : state_t0;
    wire [5:0] state_t2 = state_tag == State_Idle ? (start ? {State_Run, 4'd3} : state) : state_t1;
    always @(posedge clk) begin
        if (rst) begin
            state <= 6'd0;
        end else begin
            state <= state_t2;
        end
    end
    assign busy = state_is_Run ? 1'b1 : 1'b0;
    assign left = state_is_Run ? left_t0 : 4'd0;
    assign result = result_t0 == Op_Add ? a + b : result_t0 == Op_Sub ? a - b : a << 1;
    assign kind = a == 8'd0 ? 2'd0 : kind_t0;
    assign op = result_t0;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
